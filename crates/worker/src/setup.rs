//! Downloads the transcription models and the downloader for videos. Starts only when someone asked for them.
use crate::fail::{fail, Fail, Why};
use crate::tool::patience;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use parrot_core::download::{fetch_watched, part_of, Item};
use parrot_core::files::Files;
use parrot_core::model::{LID, TOOL};

/// Where a file goes in the data folder, and where it comes from
pub type File = (&'static str, Item<'static>);
/// Space that must stay free during and after the download
const SPARE: u64 = 500_000_000;

fn len(path: PathBuf) -> u64 { std::fs::metadata(path).map_or(0, |m| m.len()) }

pub fn size_of(items: &[(&str, Item)]) -> u64 { items.iter().map(|(_, i)| i.size).sum() }

/// Only the size is compared; the hash is checked once, after the download
pub fn have(files: &Files, (name, item): &(&str, Item)) -> bool {
    let path = files.data().join(name);
    // The downloader replaces itself, so any version will do. It counts once it can run
    if *name == TOOL.0 { return std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0); }
    len(path) == item.size
}

/// Bytes downloaded so far
pub fn got_of(files: &Files, items: &[(&str, Item)]) -> u64 {
    items.iter().map(|file| if have(files, file) { file.1.size } else { len(part_of(&files.data().join(file.0))).min(file.1.size) }).sum()
}

/// Files being downloaded right now
static BUSY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The right to download one file. A video and a switch to TinyASR can want the language model at the same time, and two writers would ruin it
struct Turn(PathBuf);
impl Turn {
    fn take(path: &Path) -> Option<Turn> {
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        if busy.iter().any(|b| b == path) { return None; }
        busy.push(path.to_path_buf());
        Some(Turn(path.to_path_buf()))
    }
}
impl Drop for Turn { fn drop(&mut self) { BUSY.lock().unwrap_or_else(PoisonError::into_inner).retain(|b| *b != self.0); } }

/// The language model is small and came later than the others, so get it when it is first needed
pub fn get_lid(files: &Files, keep: &mut dyn FnMut(u64) -> bool) -> Result<(), Fail> { get(files, &[LID], keep) }

/// Downloads all of `items`. If the connection drops, resumes up to three times. When `keep` returns `false`, stops and keeps what it has.
pub fn get(files: &Files, items: &[(&str, Item)], keep: &mut dyn FnMut(u64) -> bool) -> Result<(), Fail> {
    if items.iter().all(|i| have(files, i)) { return Ok(()); }
    // In development, use files already on this Mac as if they were downloaded, so the large models aren't fetched again
    // Tests never go to the internet, even by mistake
    let pretend = if cfg!(feature = "installed") { None } else if cfg!(test) { Some("file:///no-downloads-in-tests".into()) } else { std::env::var("YTS_MODEL_FROM").ok() };
    get_all(files, items, pretend.as_deref(), files.free_space(files.data())?, &patience, keep)
}

fn get_all(files: &Files, items: &[(&str, Item)], pretend: Option<&str>, free: u64, rest: &dyn Fn(u64) -> Duration, keep: &mut dyn FnMut(u64) -> bool) -> Result<(), Fail> {
    let need = size_of(items) - got_of(files, items);
    if free < need + SPARE { return fail(Why::NoSpace, format!("{free} bytes free, {need} bytes left to download")); }
    for (name, item) in items {
        let to = files.data().join(name);
        // Someone else may be downloading this file already, and may have finished it by the time it is our turn
        let _turn = loop {
            if let Some(turn) = Turn::take(&to) { break turn; }
            if !keep(got_of(files, items)) { return Err(Fail::Stopped); }
            std::thread::sleep(Duration::from_millis(200));
        };
        if have(files, &(name, *item)) { continue; }
        let url = pretend.map_or(item.url.to_string(), |p| format!("{p}/{}", to.file_name().unwrap_or_default().to_string_lossy()));
        let before = got_of(files, items) - len(part_of(&to)).min(item.size);
        let mut waits = [10, 30, 90].into_iter();
        while let Err(e) = fetch_watched(files, &Item { url: &url, ..*item }, &to, &mut |n| keep(before + n)) {
            match e.kind() {
                io::ErrorKind::Interrupted => return Err(Fail::Stopped),
                io::ErrorKind::ConnectionAborted => {
                    let Some(seconds) = waits.next() else { return fail(Why::Offline, e) };
                    // Keep listening for a stop while waiting
                    for _ in 0..rest(seconds).as_millis().div_ceil(200) {
                        if !keep(got_of(files, items)) { return Err(Fail::Stopped); }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
                io::ErrorKind::InvalidData => return fail(Why::Mismatch, e),
                _ => return Err(e.into()),
            }
        }
        if *name == TOOL.0 { files.make_executable(&to)?; }
    }
    Ok(())
}

#[cfg(all(test, not(feature = "installed")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn rests_and_tries_again_but_not_forever() {
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev").canonicalize().unwrap();
        let files = Files::sandbox(&dev, "setup").unwrap();
        // A server that hangs up right after connecting
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let from = format!("http://{}", server.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        std::thread::spawn(move || for one in server.incoming() { count.fetch_add(1, Ordering::SeqCst); drop(one); });
        let items = [("models/m.bin", Item { url: "", sha256: "00", size: 1000 })];
        let short = |_: u64| Duration::from_millis(1);

        assert!(matches!(get_all(&files, &items, Some(&from), 1000, &short, &mut |_| true), Err(Fail::Because(Why::NoSpace, _))));
        assert_eq!(asked.load(Ordering::SeqCst), 0, "자리가 모자라면 받기 시작하지 않는다");
        assert!(matches!(get_all(&files, &items, Some(&from), u64::MAX, &short, &mut |_| true), Err(Fail::Because(Why::Offline, _))));
        assert_eq!(asked.load(Ordering::SeqCst), 4, "처음 한 번과 다시 세 번");
        // Stops at once if the app goes away during a wait
        let begin = std::time::Instant::now();
        let mut keep = |_| begin.elapsed() < Duration::from_millis(700);
        assert!(matches!(get_all(&files, &items, Some(&from), u64::MAX, &|_| Duration::from_secs(60), &mut keep), Err(Fail::Stopped)));
        assert!(begin.elapsed() < Duration::from_secs(10));
    }

    fn fresh(name: &str) -> Files {
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev").canonicalize().unwrap();
        let _ = std::fs::remove_dir_all(dev.join("sandbox").join(name));
        Files::sandbox(&dev, name).unwrap()
    }

    #[test]
    fn a_download_cut_off_just_before_the_end_is_still_put_in_place() {
        let files = fresh("setup-last-step");
        let body = vec![7u8; 1000];
        let sha = parrot_core::hash::sha256(&body[..]).unwrap();
        let file = ("m.bin", Item { url: "", sha256: &sha, size: 1000 });
        // All of it arrived, but the worker went away before checking it
        files.write(&files.data().join("m.bin.part"), &body).unwrap();
        get(&files, &[file], &mut |_| true).unwrap();
        assert!(have(&files, &file), "다 받은 조각을 제자리에 놓는다");
    }

    #[test]
    fn two_who_want_the_same_file_at_once_get_it_once() {
        use std::io::{BufRead, BufReader, Write};
        let files = fresh("setup-twice");
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let sha = parrot_core::hash::sha256(&body[..]).unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let from = format!("http://{}", server.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let (count, sent) = (asked.clone(), body.clone());
        // A slow server, so both downloads overlap
        std::thread::spawn(move || for conn in server.incoming() {
            count.fetch_add(1, Ordering::SeqCst);
            let (mut conn, body) = (conn.unwrap(), sent.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(conn.try_clone().unwrap()).lines() { if line.unwrap().is_empty() { break; } }
                let _ = conn.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                for piece in body.chunks(20_000) { let _ = conn.write_all(piece); std::thread::sleep(Duration::from_millis(50)); }
            });
        });
        let file = ("m.bin", Item { url: "", sha256: &sha, size: body.len() as u64 });
        let one = || get_all(&files, &[file], Some(&from), u64::MAX, &|_| Duration::from_millis(1), &mut |_| true).is_ok();
        let both = std::thread::scope(|s| [s.spawn(one), s.spawn(one)].map(|t| t.join().unwrap()));
        assert_eq!(both, [true, true]);
        assert_eq!(asked.load(Ordering::SeqCst), 1, "한 번만 받는다");
        assert_eq!(std::fs::read(files.data().join("m.bin")).unwrap(), body);
    }
}
