//! Connection from the app and the AI tool to the worker. Each line in either direction is one JSON value.
use crate::files::Files;
use crate::json::{obj, Json};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Longest allowed line
pub const LONGEST_LINE: u64 = 16 * 1024 * 1024;

pub fn socket(files: &Files) -> PathBuf { files.data().join("run/worker.sock") }

pub fn version() -> String {
    // Lets dev builds test the switch to a new version
    #[cfg(not(feature = "installed"))]
    if let Ok(v) = std::env::var("YTS_VERSION") { return v; }
    env!("CARGO_PKG_VERSION").to_string()
}

/// Turns `0.0.1` into numbers that can be compared.
pub fn version_order(v: &str) -> Vec<u32> { v.split('.').map(|n| n.parse().unwrap_or(0)).collect() }

#[derive(Debug)]
pub enum Trouble {
    /// The connection was lost. The worker can be woken again to carry on
    Lost(io::Error),
    /// The worker refused. Holds a `code` and a `message` to show the user
    Refused(Json),
}

impl Trouble { pub fn code(&self) -> &str { match self { Trouble::Refused(e) => e.str("code").unwrap_or(""), Trouble::Lost(_) => "" } } }

impl From<io::Error> for Trouble { fn from(e: io::Error) -> Trouble { Trouble::Lost(e) } }

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self { Trouble::Lost(e) => write!(f, "Lost the connection to the background worker: {e}"), Trouble::Refused(e) => write!(f, "{} ({})", e.str("message").unwrap_or(""), self.code()) }
    }
}

pub struct Client { reader: BufReader<UnixStream>, writer: UnixStream, next: u32, news: VecDeque<Json> }

impl Client {
    /// How long to wait before starting a worker after a lost connection. A new version may be replacing it,
    /// and starting one right away would let the old version keep reviving the old worker
    pub const PATIENCE: Duration = Duration::from_millis(1500);

    /// Connects to the worker. Wakes it if it is off, and waits for the new one if it is an old version. `who` is `app` or `ai`.
    pub fn connect(files: &Files, who: &str) -> Result<Client, Trouble> { Client::reach(files, who, Duration::ZERO, Duration::from_secs(60)) }

    /// Connects again after the connection was lost.
    pub fn reconnect(files: &Files, who: &str) -> Result<Client, Trouble> { Client::reach(files, who, Client::PATIENCE, Duration::from_secs(60)) }

    /// Waits up to `patience` for someone else to start the worker, and gives up after `limit`.
    pub fn reach(files: &Files, who: &str, patience: Duration, limit: Duration) -> Result<Client, Trouble> {
        let begin = Instant::now();
        let until = begin + limit;
        let mut started: Option<Instant> = None;
        loop {
            let tried = short(&socket(files)).and_then(UnixStream::connect).map_err(Trouble::Lost).and_then(|s| Client::greet(s, who));
            match tried {
                // The old worker is saving its current chunk and shutting down
                Err(e) if e.code() == "E-15" && Instant::now() < until => {}
                Err(Trouble::Lost(e)) if Instant::now() < until => {
                    if e.kind() == io::ErrorKind::InvalidInput { return Err(Trouble::Lost(e)); } // the socket path is too long
                    if begin.elapsed() >= patience && started.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) { start_worker()?; started = Some(Instant::now()); }
                }
                done => return done,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn greet(stream: UnixStream, who: &str) -> Result<Client, Trouble> {
        let mut c = Client { reader: BufReader::new(stream.try_clone()?), writer: stream, next: 0, news: VecDeque::new() };
        // Setting a timeout on a connection that just dropped gives "invalid argument" on macOS. Report it as dropped, so it isn't mistaken for a path that is too long
        let wait = |c: &Client, t| c.writer.set_read_timeout(t).map_err(|_| io::Error::from(io::ErrorKind::ConnectionReset));
        wait(&c, Some(Duration::from_secs(5)))?;
        c.call("hello", obj([("version", version().into()), ("client", who.into())]))?;
        wait(&c, None)?;
        Ok(c)
    }

    fn read(&mut self) -> io::Result<Json> {
        let mut line = String::new();
        if io::Read::take(&mut self.reader, LONGEST_LINE).read_line(&mut line)? == 0 { return Err(io::ErrorKind::UnexpectedEof.into()); }
        Json::parse(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn call(&mut self, method: &str, params: Json) -> Result<Json, Trouble> {
        self.next += 1;
        let id = f64::from(self.next);
        self.writer.write_all(format!("{}\n", obj([("id", id.into()), ("method", method.into()), ("params", params)])).as_bytes())?;
        loop {
            let answer = self.read()?;
            if answer.num("id") != Some(id) { self.news.push_back(answer); continue; }
            if let Some(e) = answer.get("error") { return Err(Trouble::Refused(e.clone())); }
            return Ok(answer.get("result").cloned().unwrap_or(Json::Null));
        }
    }

    /// Waits for one event from the worker. Use after calling `watch`.
    pub fn news(&mut self) -> io::Result<Json> {
        match self.news.pop_front() { Some(n) => Ok(n), None => self.read() }
    }
}

/// macOS limits socket paths to 103 bytes. If a long user name exceeds that, change to the folder and use only the file name.
/// This is safe because our programs always use absolute paths, so the current folder doesn't matter.
pub fn short(path: &Path) -> io::Result<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) if path.as_os_str().len() > 103 => { std::env::set_current_dir(dir)?; Ok(PathBuf::from(name)) }
        _ => Ok(path.to_path_buf()),
    }
}

/// Starts the worker that sits next to this program. It is detached so it outlives the caller.
fn start_worker() -> io::Result<()> {
    let path = std::env::current_exe()?.with_file_name("parrot-worker");
    let mut child = Command::new(path).arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()?;
    // Reap it if it exits right away because another worker is already running
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        assert!(version_order("0.0.10") > version_order("0.0.9"));
        assert!(version_order("1.0") > version_order("0.9.9"));
        assert_eq!(version_order("0.0.1"), version_order("0.0.1"));
    }
}
