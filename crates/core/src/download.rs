//! Downloads a file and puts it in place only when its hash matches.
use crate::files::Files;
use crate::hash::sha256_file;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    pub url: &'a str,
    pub sha256: &'a str,
    pub size: u64,
}

pub fn part_of(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

/// Whether the file exists and both its size and hash match.
pub fn is_good(dest: &Path, item: &Item) -> io::Result<bool> {
    match fs::metadata(dest) {
        Ok(m) if m.is_file() && m.len() == item.size => Ok(sha256_file(dest)? == item.sha256),
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The installed build downloads over https only. Dev builds also accept local sources so tests can fake a server.
const PROTOCOLS: &str = if cfg!(feature = "installed") { "=https" } else { "=https,http,file" };

/// Passes `curl`'s output to `take`. Calls it with `None` every 0.1 s even when nothing arrives, so waiting on a slow server can be stopped.
/// If `take` returns an error, kills `curl` and returns that error.
fn pour(curl: &mut Child, take: &mut dyn FnMut(Option<&[u8]>) -> io::Result<()>) -> io::Result<std::process::ExitStatus> {
    #[repr(C)]
    struct PollFd { fd: RawFd, events: i16, revents: i16 }
    extern "C" { fn poll(fds: *mut PollFd, count: u32, timeout: i32) -> i32; }
    const POLLIN: i16 = 1;
    let done: io::Result<()> = (|| {
        let mut from = curl.stdout.take().ok_or_else(|| io::Error::other("no pipe to read the download from"))?;
        let mut buf = vec![0; 1 << 20];
        loop {
            let mut wait = PollFd { fd: from.as_raw_fd(), events: POLLIN, revents: 0 };
            // SAFETY: passes one valid struct that points at one open pipe
            if unsafe { poll(&mut wait, 1, 100) } <= 0 { take(None)?; continue; }
            let n = match from.read(&mut buf) { Err(e) if e.kind() == io::ErrorKind::Interrupted => continue, n => n? };
            if n == 0 { return Ok(()); }
            take(Some(&buf[..n]))?;
        }
    })();
    if done.is_err() { let _ = curl.kill(); }
    let status = curl.wait()?;
    done.map(|_| status)
}

/// Reads a small text into memory. Refuses anything over `most` bytes. Stops with `Interrupted` when `keep` returns `false`.
pub fn read(url: &str, most: u64, keep: &mut dyn FnMut() -> bool) -> io::Result<Vec<u8>> {
    let mut curl = Command::new("/usr/bin/curl")
        .args(["-q", "-fsSL", "--proto", PROTOCOLS, "--proto-redir", "=https", "--connect-timeout", "20", "--max-time", "60", "--max-filesize", &most.to_string(), "--"])
        .arg(url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let failed = |why: String| io::Error::new(io::ErrorKind::ConnectionAborted, format!("download failed ({why}): {url}"));
    let mut text = Vec::new();
    let status = pour(&mut curl, &mut |more| {
        text.extend_from_slice(more.unwrap_or_default());
        if text.len() as u64 > most { return Err(failed("too large".into())); }
        if keep() { Ok(()) } else { Err(io::ErrorKind::Interrupted.into()) }
    })?;
    if status.success() { Ok(text) } else { Err(failed(status.to_string())) }
}

/// Returns `false` if a good file is already there, `true` if it was downloaded.
///
/// - If the connection drops, keeps what arrived and returns `ConnectionAborted`. The next call resumes from there.
/// - If the finished file has the wrong content, deletes it and downloads once more. Wrong again is `InvalidData`.
/// - Not enough disk space is `StorageFull`.
pub fn fetch(files: &Files, item: &Item, dest: &Path) -> io::Result<bool> { fetch_watched(files, item, dest, &mut |_| true) }

/// Same as `fetch`, but reports the bytes received so far to `keep`. If `keep` returns `false`, keeps what arrived and stops with `Interrupted`.
pub fn fetch_watched(files: &Files, item: &Item, dest: &Path, keep: &mut dyn FnMut(u64) -> bool) -> io::Result<bool> {
    if is_good(dest, item)? { return Ok(false); }
    if let Some(dir) = dest.parent() { files.create_dir(dir)?; }
    let part = part_of(dest);
    for _ in 0..2 {
        let mut out = files.append(&part)?;
        let mut got = fs::metadata(&part)?.len();
        if got < item.size {
            // We write the file, not curl. If this process dies suddenly, curl loses its output and exits too
            let mut curl = Command::new("/usr/bin/curl")
                // -q: ignore the user's curl config.
                // No --retry: with it, the curl on macOS exits with 0 even when it fails.
                .args(["-q", "-fSL", "--no-progress-meter", "--proto", PROTOCOLS, "--proto-redir", "=https", "--connect-timeout", "20"])
                // A minute without data counts as a dropped connection. Anything larger than the expected size is refused
                .args(["--speed-limit", "1", "--speed-time", "60", "--max-filesize", &item.size.to_string()])
                .args((got > 0).then(|| ["-C".to_string(), got.to_string()]).into_iter().flatten())
                .arg("--").arg(item.url).stdin(Stdio::null()).stdout(Stdio::piped()).spawn()?;
            let done = pour(&mut curl, &mut |more| {
                let more = more.unwrap_or_default();
                if got + more.len() as u64 > item.size { return Err(io::ErrorKind::FileTooLarge.into()); }
                out.write_all(more)?;
                got += more.len() as u64;
                if keep(got) { Ok(()) } else { Err(io::ErrorKind::Interrupted.into()) }
            });
            let status = match done {
                Err(e) if e.kind() == io::ErrorKind::FileTooLarge => { files.remove_file(&part)?; continue; }
                done => done?,
            };
            match status.code() {
                // The server can't resume (33, 36) or the file is too large (63): drop the partial file
                Some(33 | 36 | 63) => { files.remove_file(&part)?; continue; }
                _ if !status.success() =>
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, format!("download incomplete ({status}). Trying again continues from here: {}", item.url))),
                _ => {}
            }
        }
        out.sync_all()?;
        if is_good(&part, item)? {
            files.rename(&part, dest)?;
            return Ok(true);
        }
        files.remove_file(&part)?;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, format!("the downloaded file isn’t the expected one, so it won’t be used: {}", item.url)))
}

#[cfg(all(test, not(feature = "installed")))]
mod tests {
    use super::*;
    use crate::hash::sha256;

    #[test]
    fn wrong_content_is_replaced_or_refused() {
        let files = crate::files::tests::fresh("download");
        let source = files.library().join("source.bin");
        files.write(&source, &vec![7u8; 300_000]).unwrap();
        let url = format!("file://{}", source.display());
        let sha = sha256(&vec![7u8; 300_000][..]).unwrap();
        let item = Item { url: &url, sha256: &sha, size: 300_000 };
        let dest = files.data().join("models/m.bin");

        assert!(fetch(&files, &item, &dest).unwrap());
        assert!(!fetch(&files, &item, &dest).unwrap(), "이미 있으면 다시 받지 않는다");

        let mut broken = fs::read(&dest).unwrap();
        broken[1234] = 0;
        files.write(&dest, &broken).unwrap();
        assert!(fetch(&files, &item, &dest).unwrap());
        assert!(is_good(&dest, &item).unwrap());

        // A partial file is resumed; if its content was wrong, the download starts over
        for start in [vec![7u8; 1000], vec![1u8; 1000]] {
            files.remove_file(&dest).unwrap();
            files.write(&part_of(&dest), &start).unwrap();
            assert!(fetch(&files, &item, &dest).unwrap());
            assert!(is_good(&dest, &item).unwrap());
        }

        // When told to stop, keeps what arrived
        files.remove_file(&dest).unwrap();
        let mut told = 0;
        assert_eq!(fetch_watched(&files, &item, &dest, &mut |n| { told = n; false }).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(told > 0 && fs::metadata(part_of(&dest)).unwrap().len() == told);
        assert!(fetch(&files, &item, &dest).unwrap());

        files.remove_file(&dest).unwrap();
        let bad = Item { sha256: "00", ..item };
        assert_eq!(fetch(&files, &bad, &dest).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!dest.exists() && !part_of(&dest).exists());
    }

    #[test]
    fn stops_even_when_the_server_says_nothing() {
        let files = crate::files::tests::fresh("download-silent");
        // Accepts the connection but never answers
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.bin", listener.local_addr().unwrap());
        let begin = std::time::Instant::now();
        let soon = || begin.elapsed() < std::time::Duration::from_millis(300);
        assert_eq!(read(&url, 1000, &mut || soon()).unwrap_err().kind(), io::ErrorKind::Interrupted);
        let item = Item { url: &url, sha256: "00", size: 1000 };
        assert_eq!(fetch_watched(&files, &item, &files.data().join("m.bin"), &mut |_| soon()).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(begin.elapsed() < std::time::Duration::from_secs(5));
    }

    /// Small server that answers each request with the next `Reply`. Returns the Range starts it received.
    enum Reply { Cut(usize), Full, IgnoreRange, TooBig, Short }

    fn serve(body: Vec<u8>, replies: Vec<Reply>) -> (String, std::thread::JoinHandle<Vec<usize>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/m.bin", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || replies.into_iter().map(|reply| {
            // Fail instead of waiting forever if the client never connects
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let mut conn = loop {
                match listener.accept() {
                    Ok((conn, _)) => break conn,
                    Err(_) if std::time::Instant::now() < end => std::thread::sleep(std::time::Duration::from_millis(5)),
                    Err(e) => panic!("아무도 부르지 않았어요: {e}"),
                }
            };
            conn.set_nonblocking(false).unwrap();
            let mut from = 0;
            for line in BufReader::new(conn.try_clone().unwrap()).lines() {
                let line = line.unwrap().to_lowercase();
                if line.is_empty() { break; }
                if let Some(r) = line.strip_prefix("range: bytes=") { from = r.trim_end_matches('-').parse().unwrap(); }
            }
            let total = body.len();
            let partial = |from: usize| if from == 0 { "HTTP/1.1 200 OK\r\n".to_string() } else {
                format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{total}\r\n", total - 1)
            };
            let (head, data, len) = match reply {
                Reply::Cut(n) => (partial(from), &body[from..from + n], total - from),
                Reply::Full => (partial(from), &body[from..], total - from),
                Reply::IgnoreRange => (partial(0), &body[..], total),
                Reply::TooBig => (partial(0), &body[..], total * 10),
                Reply::Short => (partial(0), &body[..1000], 1000),
            };
            // The client may hang up first
            let _ = conn.write_all(format!("{head}Content-Length: {len}\r\nConnection: close\r\n\r\n").as_bytes());
            let _ = conn.write_all(data);
            from
        }).collect());
        (url, thread)
    }

    #[test]
    fn broken_connection_keeps_what_arrived() {
        let files = crate::files::tests::fresh("download-cut");
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let sha = sha256(&body[..]).unwrap();
        let dest = files.data().join("m.bin");
        let len = || fs::metadata(part_of(&dest)).unwrap().len();
        let kind = |url: &str| fetch(&files, &Item { url, sha256: &sha, size: 300_000 }, &dest).map_err(|e| e.kind());

        let (url, server) = serve(body.clone(), vec![Reply::Cut(100_000), Reply::Cut(50_000), Reply::Full]);
        assert_eq!(kind(&url), Err(io::ErrorKind::ConnectionAborted));
        assert_eq!(len(), 100_000);
        assert_eq!(kind(&url), Err(io::ErrorKind::ConnectionAborted));
        assert_eq!(len(), 150_000);
        assert_eq!(kind("http://127.0.0.1:1/m.bin"), Err(io::ErrorKind::ConnectionAborted), "연결이 안 될 때");
        assert_eq!(len(), 150_000);
        assert_eq!(kind(&url), Ok(true));
        assert_eq!(server.join().unwrap(), [0, 100_000, 150_000]);
    }

    #[test]
    fn restarts_when_resume_is_refused_and_never_takes_too_much() {
        let files = crate::files::tests::fresh("download-refused");
        let body = vec![9u8; 300_000];
        let sha = sha256(&body[..]).unwrap();
        let dest = files.data().join("m.bin");

        files.write(&part_of(&dest), &body[..1000]).unwrap();
        let (url, server) = serve(body.clone(), vec![Reply::IgnoreRange, Reply::Full]);
        assert!(fetch(&files, &Item { url: &url, sha256: &sha, size: 300_000 }, &dest).unwrap());
        assert_eq!(server.join().unwrap(), [1000, 0]);

        files.remove_file(&dest).unwrap();
        let (url, server) = serve(body, vec![Reply::TooBig, Reply::TooBig]);
        let e = fetch(&files, &Item { url: &url, sha256: &sha, size: 300_000 }, &dest).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(!part_of(&dest).exists());
        server.join().unwrap();

        // A clean finish that is too short is a different file, not a dropped connection
        let (url, server) = serve(vec![9u8; 300_000], vec![Reply::Short, Reply::Short]);
        assert_eq!(fetch(&files, &Item { url: &url, sha256: &sha, size: 300_000 }, &dest).unwrap_err().kind(), io::ErrorKind::InvalidData);
        server.join().unwrap();
    }
}
