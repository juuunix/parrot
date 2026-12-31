//! Opens the socket and accepts connections. Only the process holding the lock file works.
use crate::fail::{Fail, Why};
use crate::hub::Hub;
use std::fs::{File, Permissions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{channel, sync_channel, Sender};
use std::sync::Arc;
use std::time::Duration;
use parrot_core::client::{short, socket, version, LONGEST_LINE};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::log::{request_id, Level, Log};

pub fn serve() -> io::Result<()> {
    let files = Files::open()?;
    let run = files.create_dir(&files.data().join("run"))?;
    std::fs::set_permissions(&run, Permissions::from_mode(0o700))?;
    let lock: File = files.append(&run.join("worker.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        // A worker is already running
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let log = Log::new(files.clone());
    let me = request_id()?;
    let (panic_log, panic_id) = (log.clone(), me.clone());
    std::panic::set_hook(Box::new(move |p| panic_log.write(Level::Error, "worker.panicked", &panic_id, obj([("detail", p.to_string().into())]))));
    log.write(Level::Info, "worker.started", &me, obj([("version", version().into()), ("pid", std::process::id().into())]));

    let hub = Arc::new(Hub::new(files.clone(), log.clone())?);
    let path = files.for_others(&socket(&files))?;
    if path.symlink_metadata().is_ok() { files.remove_file(&path)?; }
    let listener = UnixListener::bind(short(&path)?)?;
    std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;

    let doors = hub.clone();
    std::thread::spawn(move || for (n, conn) in listener.incoming().enumerate() {
        let hub = doors.clone();
        match conn { Ok(conn) => { std::thread::spawn(move || talk(&hub, n as u64, conn)); } Err(_) => std::thread::sleep(Duration::from_millis(100)) }
    });
    let runner = hub.clone();
    let runner = std::thread::spawn(move || runner.run_jobs());
    // The model download isn't waited for on exit. What it has so far is always on disk
    let getter = hub.clone();
    std::thread::spawn(move || getter.run_setup());
    let pictures = hub.clone();
    std::thread::spawn(move || pictures.keep_thumbs());
    let mut tidied: Option<std::time::Instant> = None;
    while !hub.may_quit() {
        if tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(86_400)) { hub.tidy(); tidied = Some(std::time::Instant::now()); }
        std::thread::sleep(Duration::from_millis(500));
        // If the transcription thread died unexpectedly, it is better to quit and start fresh next time.
        // If transcripts are being moved, wait for that first
        if runner.is_finished() && !hub.is_moving() { break; }
    }
    let _ = files.remove_file(&path);
    log.write(Level::Info, "worker.stopped", &me, obj([]));
    // The lock is released when the process ends, and the remaining connections close with it
    drop(lock);
    Ok(())
}

pub fn talk(hub: &Hub, me: u64, conn: UnixStream) {
    let Ok(mut out) = conn.try_clone() else { return };
    let (tell, news) = channel::<Json>();
    std::thread::spawn(move || { for line in news { if out.write_all(format!("{line}\n").as_bytes()).is_err() { break; } } let _ = out.shutdown(std::net::Shutdown::Both); });
    let mut reader = BufReader::new(conn);
    let mut line = Vec::new();
    let mut read = || {
        line.clear();
        match reader.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line) { Ok(n) if n > 0 && line.ends_with(b"\n") => {} _ => return None }
        std::str::from_utf8(&line).ok().and_then(|l| Json::parse(l).ok())
    };
    if !read().is_some_and(|hello| greet(hub, me, &hello, &tell)) { return; }
    // Read and work on separate threads, so a dropped connection is noticed even during a long request
    let (asked, asks) = sync_channel::<Json>(64);
    std::thread::scope(|s| {
        s.spawn(move || {
            for ask in asks {
                let answer = hub.call(me, ask.str("method").unwrap_or(""), ask.get("params").unwrap_or(&Json::Null));
                if tell.send(reply(&ask, answer)).is_err() { break; }
            }
        });
        while let Some(ask) = read() { if asked.send(ask).is_err() { break; } }
        hub.hang_up(me);
        drop(asked);
    });
    hub.leave(me);
}

fn greet(hub: &Hub, me: u64, ask: &Json, tell: &Sender<Json>) -> bool {
    let word = |k: &str| ask.get("params").and_then(|p| p.str(k)).unwrap_or("").to_string();
    let who = word("client");
    if ask.str("method") != Some("hello") || !["app", "ai"].contains(&who.as_str()) { return false; }
    let done = hub.join(me, who == "app", &word("version"), tell.clone());
    let ok = done.is_ok();
    if ok { hub.log.write(Level::Info, "client.connected", &request_id().unwrap_or_default(), obj([("client", who.as_str().into())])); }
    let _ = tell.send(reply(ask, done.map(|()| obj([("version", version().into())])).map_err(|w| Fail::Because(w, String::new()))));
    ok
}

fn reply(ask: &Json, answer: Result<Json, Fail>) -> Json {
    let id = ask.get("id").cloned().unwrap_or(Json::Null);
    match answer {
        Ok(result) => obj([("id", id), ("result", result)]),
        Err(Fail::Because(why, _)) => obj([("id", id), ("error", why.to_json())]),
        Err(Fail::Stopped) => obj([("id", id), ("error", Why::Unknown.to_json())]),
    }
}
