//! Runs the downloader (yt-dlp) and replaces it with a new version when a change at YouTube makes it outdated.
use crate::child::Stop;
use crate::fail::{Fail, Why};
use crate::youtube::YtDlp;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, SystemTime};
use parrot_core::download::{fetch_watched, read, Item};
use parrot_core::files::Files;
use parrot_core::hash::sha256_file;
use parrot_core::json::{obj, Json};
use parrot_core::log::{Level, Log};
use parrot_core::time;

const NEWS: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const NAME: &str = "yt-dlp_macos";
const DAY: f64 = 86_400_000.0;
/// The downloader is about 36 MB. Anything much larger is wrong
const BIGGEST: u64 = 200_000_000;

/// How long to wait before a retry. Dev builds can divide it for testing, for example with `YTS_HURRY=60`
pub fn patience(seconds: u64) -> Duration {
    let hurry = if cfg!(feature = "installed") { None } else { std::env::var("YTS_HURRY").ok().and_then(|v| v.parse::<f64>().ok()).filter(|v| *v >= 1.0) };
    Duration::from_secs_f64(seconds as f64 / hurry.unwrap_or(1.0))
}

struct Newest { version: String, url: String, sha256: String, size: u64 }

pub struct Tool {
    files: Files,
    log: Log,
    changing: Mutex<()>,
    /// Where dev builds read the release info from instead
    pretend: Option<String>,
}

impl Tool {
    pub fn new(files: Files, log: Log) -> Tool { Tool { files, log, changing: Mutex::default(), pretend: if cfg!(feature = "installed") { None } else { std::env::var("YTS_TOOL_NEWS").ok() } } }

    /// Copies the bundled downloader the first time only. Later it gets updated, so it must not be overwritten.
    pub fn unpack(&self) -> io::Result<()> {
        let from = std::env::current_exe()?.with_file_name("../Resources/yt-dlp");
        let to = self.dir().join("yt-dlp");
        if to.is_file() || !from.is_file() { return Ok(()); }
        self.files.create_dir(&self.dir())?;
        // Copy first, then rename, so an interruption never leaves half a file in use
        let fresh = self.dir().join("yt-dlp.new");
        self.files.write(&fresh, &std::fs::read(from)?)?;
        self.files.make_executable(&fresh)?;
        self.files.rename(&fresh, &to)
    }

    fn dir(&self) -> PathBuf { self.files.data().join("tools") }

    /// Used to notice when the current downloader has been replaced
    fn mark(&self) -> Option<(SystemTime, u64)> { std::fs::metadata(self.dir().join("yt-dlp")).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) }

    /// Runs the downloader. If YouTube seems to have changed, updates it and tries once more.
    pub fn run<T>(&self, request: &str, stop: &Stop, ask: &mut dyn FnMut(&YtDlp) -> Result<T, Fail>) -> Result<T, Fail> {
        let yt = YtDlp::new(self.files.clone());
        let before = self.mark();
        let first = ask(&yt);
        let Err(Fail::Because(Why::Unreadable, detail)) = &first else { if first.is_ok() { self.trust(&before); } return first };
        self.log.write(Level::Warn, "tool.outdated", request, obj([("detail", detail.as_str().into())]));
        // If the worker quit after an update but before the new version was seen working, go back to the previous one
        if self.untried().is_file() {
            let _one = self.hold(stop)?;
            if self.mark() == before { self.go_back(request)?; return first; }
        }
        let mine = {
            let _one = self.hold(stop)?;
            // If another video already caused an update in the meantime, use that
            if self.mark() != before { false } else {
                match self.renew(request, stop) {
                    Ok(true) => true,
                    Ok(false) => return first,
                    // If the new version can't be downloaded, keep using the current one
                    Err(e) => {
                        stop.check()?;
                        let kind = if e.kind() == io::ErrorKind::InvalidData { "download.mismatch" } else { "tool.kept" };
                        self.log.write(Level::Warn, kind, request, obj([("detail", e.to_string().into())]));
                        return first;
                    }
                }
            }
        };
        stop.check()?;
        let after = self.mark();
        let again = ask(&yt);
        if again.is_ok() { self.trust(&after); }
        if mine && matches!(again, Err(Fail::Because(Why::Unreadable, _))) {
            let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
            if self.mark() == after { self.go_back(request)?; }
        }
        again
    }

    /// Marks a new version that has never been seen working
    fn untried(&self) -> PathBuf { self.dir().join("untried") }
    /// `used` worked. If the downloader was replaced meanwhile, that says nothing about the new one
    fn trust(&self, used: &Option<(SystemTime, u64)>) { if self.untried().is_file() && self.mark() == *used { let _ = self.files.remove_file(&self.untried()); } }

    /// Keeps other videos out while the downloader is being replaced. The wait can be stopped
    fn hold(&self, stop: &Stop) -> Result<MutexGuard<'_, ()>, Fail> {
        loop {
            match self.changing.try_lock() {
                Ok(one) => return Ok(one),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => stop.sleep(Duration::from_millis(100))?,
            }
        }
    }

    /// Goes back to the previous version. Without a saved copy, keeps the current one
    fn go_back(&self, request: &str) -> io::Result<()> {
        let prev = self.dir().join("yt-dlp.prev");
        if prev.is_file() {
            self.files.rename(&prev, &self.dir().join("yt-dlp"))?;
            self.log.write(Level::Warn, "tool.restored", request, obj([]));
        }
        if self.untried().is_file() { self.files.remove_file(&self.untried())?; }
        Ok(())
    }

    /// Updates if the official GitHub has a different version. Checks at most once a day.
    fn renew(&self, request: &str, stop: &Stop) -> io::Result<bool> {
        let looked = self.dir().join("looked");
        let now = time::now_millis() as f64;
        let last = std::fs::read_to_string(&looked).ok().and_then(|t| t.trim().parse::<f64>().ok());
        if last.is_some_and(|t| (0.0..DAY).contains(&(now - t))) { return Ok(false); }

        let done = self.replace(request, stop);
        // If the connection dropped or we were stopped, it doesn't count as today's check. Next time it resumes the download
        let settled = match &done { Ok(_) => true, Err(e) => !stop.is_stopped() && matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::Other) };
        if settled { self.files.write(&looked, format!("{now}\n").as_bytes())?; }
        done
    }

    fn replace(&self, request: &str, stop: &Stop) -> io::Result<bool> {
        let news = read(self.pretend.as_deref().unwrap_or(NEWS), 5_000_000, &mut || !stop.is_stopped())?;
        let Newest { version, url, sha256, size } = self.newest(&news)?;
        let (tool, fresh) = (self.dir().join("yt-dlp"), self.dir().join("yt-dlp.new"));
        if sha256_file(&tool)? == sha256 { return Ok(false); }
        fetch_watched(&self.files, &Item { url: &url, sha256: &sha256, size }, &fresh, &mut |_| !stop.is_stopped())?;
        self.files.make_executable(&fresh)?;
        if !YtDlp::new(self.files.clone()).works(&fresh, stop) {
            // If we were stopped while trying it, keep the download and try it again next time
            if stop.is_stopped() { return Err(io::ErrorKind::Interrupted.into()); }
            self.files.remove_file(&fresh)?;
            return Err(io::Error::other(format!("the new version doesn’t start: {version}")));
        }
        // Save the previous version, then swap in one step, so there is always a usable downloader
        let prev = self.dir().join("yt-dlp.prev");
        self.files.write(&prev, &std::fs::read(&tool)?)?;
        self.files.make_executable(&prev)?;
        self.files.write(&self.untried(), b"")?;
        self.files.rename(&fresh, &tool)?;
        self.log.write(Level::Info, "tool.replaced", request, obj([("version", version.into())]));
        Ok(true)
    }

    /// Finds the macOS file in the release info. Only accepts files from the official release page with a published hash.
    fn newest(&self, news: &[u8]) -> io::Result<Newest> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        let news = std::str::from_utf8(news).ok().and_then(|t| Json::parse(t).ok()).ok_or_else(|| bad("couldn’t read the release info"))?;
        let version = news.str("tag_name").unwrap_or("").to_string();
        let asset = news.get("assets").and_then(Json::as_arr).and_then(|a| a.iter().find(|a| a.str("name") == Some(NAME))).ok_or_else(|| bad("no file for macOS"))?;
        let sha256 = asset.str("digest").and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).ok_or_else(|| bad("no published hash"))?.to_string();
        let (url, size) = (asset.str("browser_download_url").unwrap_or("").to_string(), asset.num("size").unwrap_or(0.0) as u64);
        if self.pretend.is_none() && !url.starts_with("https://github.com/yt-dlp/yt-dlp/releases/download/") { return Err(bad("not the official download address")); }
        if size == 0 || size > BIGGEST { return Err(bad("unexpected size")); }
        Ok(Newest { version, url, sha256, size })
    }
}

#[cfg(all(test, not(feature = "installed")))]
mod tests {
    use super::*;
    use parrot_core::hash::sha256;

    const OLD: &str = "#!/bin/sh\n[ \"$3\" = --version ] && exit 0\necho 'ERROR: [youtube] a: Unable to extract player response' >&2; exit 1\n";
    const NEW: &str = "#!/bin/sh\n[ \"$3\" = --version ] && exit 0\necho '{\"id\":\"aaaaaaaaaaa\",\"title\":\"새것\",\"duration\":10}'\n";

    /// Sets up an outdated downloader with `body` available as the new version.
    fn tool(name: &str, body: &str, sha: &str) -> Tool {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), name).unwrap();
        let dir = files.create_dir(&files.data().join("tools")).unwrap();
        for f in std::fs::read_dir(&dir).unwrap() { files.remove_file(&f.unwrap().path()).unwrap(); }
        files.write(&dir.join("yt-dlp"), OLD.as_bytes()).unwrap();
        files.make_executable(&dir.join("yt-dlp")).unwrap();
        let source = files.library().join("fresh.bin");
        files.write(&source, body.as_bytes()).unwrap();
        let asset = obj([("name", NAME.into()), ("digest", format!("sha256:{sha}").into()), ("size", body.len().into()), ("browser_download_url", format!("file://{}", source.display()).into())]);
        let news = files.library().join("news.json");
        files.write(&news, obj([("tag_name", "2099.01.01".into()), ("assets", vec![asset].into())]).to_string().as_bytes()).unwrap();
        Tool { pretend: Some(format!("file://{}", news.display())), ..Tool::new(files.clone(), Log::new(files)) }
    }

    fn title(t: &Tool) -> Result<String, Fail> { let stop = Stop::default(); t.run("r", &stop, &mut |yt| yt.info("aaaaaaaaaaa", &stop)).map(|v| v.title) }
    fn now(t: &Tool) -> String { std::fs::read_to_string(t.dir().join("yt-dlp")).unwrap() }

    #[test]
    fn outdated_tool_is_replaced_and_tried_again() {
        let t = tool("tool-new", NEW, &sha256(NEW.as_bytes()).unwrap());
        assert_eq!(title(&t).unwrap(), "새것");
        assert_eq!(now(&t), NEW);
        assert_eq!(std::fs::read_to_string(t.dir().join("yt-dlp.prev")).unwrap(), OLD);
    }

    #[test]
    fn wrong_or_broken_new_tool_is_not_used() {
        let dead = "#!/bin/sh\nexit 1\n";
        let useless = format!("{OLD}# 이것도 안 된다\n");
        for (name, body, sha) in [("tool-hash", NEW, "0".repeat(64)), ("tool-dead", dead, sha256(dead.as_bytes()).unwrap()), ("tool-useless", &useless, sha256(useless.as_bytes()).unwrap())] {
            let t = tool(name, body, &sha);
            assert!(matches!(title(&t), Err(Fail::Because(Why::Unreadable, _))), "{name}");
            assert_eq!(now(&t), OLD, "{name}");
            // Checks only once a day
            assert!(!t.renew("r", &Stop::default()).unwrap(), "{name}");
        }
    }

    #[test]
    fn new_tool_that_was_never_seen_working_is_put_back() {
        let useless = format!("{OLD}# 이것도 안 된다\n");
        let t = tool("tool-untried", &useless, &sha256(useless.as_bytes()).unwrap());
        // Quit right after the update
        assert!(t.renew("r", &Stop::default()).unwrap() && now(&t) == useless);
        assert!(title(&t).is_err());
        assert_eq!(now(&t), OLD);
        // A version once seen working is not rolled back when it becomes outdated later
        let t = tool("tool-tried", NEW, &sha256(NEW.as_bytes()).unwrap());
        assert_eq!(title(&t).unwrap(), "새것");
        t.files.write(&t.dir().join("yt-dlp"), useless.as_bytes()).unwrap();
        t.files.make_executable(&t.dir().join("yt-dlp")).unwrap();
        assert!(title(&t).is_err());
        assert_eq!(now(&t), useless);
    }

    #[test]
    fn cut_or_stopped_while_getting_the_new_tool() {
        let t = tool("tool-cut", NEW, &sha256(NEW.as_bytes()).unwrap());
        let source = t.files.library().join("fresh.bin");
        let away = t.files.library().join("away.bin");
        // A dropped download doesn't count as today's check, so the update can happen as soon as the connection is back
        t.files.rename(&source, &away).unwrap();
        assert!(matches!(title(&t), Err(Fail::Because(Why::Unreadable, _))));
        t.files.rename(&away, &source).unwrap();
        assert_eq!(title(&t).unwrap(), "새것");

        // The same goes for stopping while the finished download is being tried. The file is kept too
        let slow = NEW.replacen("exit 0", "{ sleep 1; exit 0; }", 1);
        let t = tool("tool-trying", &slow, &sha256(slow.as_bytes()).unwrap());
        let stop = Stop::default();
        std::thread::scope(|s| {
            s.spawn(|| { let fresh = t.dir().join("yt-dlp.new"); while !fresh.exists() { std::thread::sleep(Duration::from_millis(20)); } std::thread::sleep(Duration::from_millis(300)); stop.stop(); });
            assert!(matches!(t.run("r", &stop, &mut |yt| yt.info("aaaaaaaaaaa", &Stop::default())), Err(Fail::Stopped)));
        });
        assert!(t.dir().join("yt-dlp.new").exists() && !t.dir().join("looked").exists());
        assert_eq!(title(&t).unwrap(), "새것");

        // Waiting on a server that never answers can be stopped too
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let t = Tool { pretend: Some(format!("http://{}/", listener.local_addr().unwrap())), ..tool("tool-silent", NEW, "") };
        let (stop, begin) = (Stop::default(), std::time::Instant::now());
        std::thread::scope(|s| {
            s.spawn(|| { std::thread::sleep(Duration::from_millis(500)); stop.stop(); });
            assert!(matches!(t.run("r", &stop, &mut |yt| yt.info("aaaaaaaaaaa", &Stop::default())), Err(Fail::Stopped)));
        });
        assert!(begin.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn blocked_video_never_changes_the_tool() {
        let t = tool("tool-blocked", NEW, &sha256(NEW.as_bytes()).unwrap());
        let mut asked = 0;
        let r: Result<(), Fail> = t.run("r", &Stop::default(), &mut |_| { asked += 1; crate::fail::fail(Why::Blocked, "") });
        assert!(matches!(r, Err(Fail::Because(Why::Blocked, _))) && asked == 1);
        assert_eq!(now(&t), OLD);
        assert!(!t.dir().join("looked").exists());
    }
}
