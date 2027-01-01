//! Updates the app: looks for a new version on GitHub, downloads it, and swaps the app.
//!
//! A release has two files: the disk image people install from, and `update.json`, which says which version it is and what its hash is.
//! `update.json` is signed with our release key. Without a good signature nothing in it is used, so a changed release can't get installed.
//! When to look and when to swap is decided in swift/Sources/Parrot/App/Update.swift.
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use parrot_core::client::{version, version_order};
use parrot_core::download::{fetch_watched, part_of, read, Item};
use parrot_core::files::{can_change, running_app, Files};
use parrot_core::json::{obj, Json};
use parrot_core::log::{request_id, Level, Log};
use parrot_core::signature::{is_signed, PUBLIC_KEY};

const RELEASES: &str = "https://github.com/juuunix/parrot/releases";
/// The disk image is about 45 MB. Anything much larger is wrong
const BIGGEST: u64 = 500_000_000;
/// Room for the disk image and the app unpacked from it
const ROOM: u64 = 400_000_000;

#[derive(Clone, Debug, PartialEq)]
struct Found { version: String, url: String, sha256: String, size: u64 }

/// Why something didn't work, as the UI knows it
#[derive(Clone, Copy, Debug, PartialEq)]
enum Why {
    /// Couldn't look for a new version
    Look,
    /// The download was cut off. Trying again continues from there
    Get,
    /// Not the file we signed
    Damaged,
    Space,
    /// The app is somewhere it can't be replaced, such as the disk image it came in
    Place,
    Swap,
}

impl Why {
    fn name(self) -> &'static str { match self { Why::Look => "look", Why::Get => "get", Why::Damaged => "damaged", Why::Space => "space", Why::Place => "place", Why::Swap => "swap" } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State { Idle, Looking, Latest, New, Getting, Got, Swapping, Swapped }

impl State {
    fn name(self) -> &'static str {
        match self { State::Idle => "idle", State::Looking => "looking", State::Latest => "latest", State::New => "new", State::Getting => "getting", State::Got => "got", State::Swapping => "swapping", State::Swapped => "swapped" }
    }
    fn busy(self) -> bool { matches!(self, State::Looking | State::Getting | State::Swapping | State::Swapped) }
}

struct Now { state: State, found: Option<Found>, got: u64, why: Option<Why> }

/// Where releases are and which key signs them. Tests and dev builds can use their own.
struct Source { news: String, files: Option<String>, key: String }

impl Source {
    fn real() -> Source {
        #[cfg(not(feature = "installed"))]
        if let (Ok(from), Ok(key)) = (std::env::var("YTS_UPDATE"), std::env::var("YTS_UPDATE_KEY")) { return Source { news: format!("{from}/update.json"), files: Some(from), key }; }
        Source { news: format!("{RELEASES}/latest/download/update.json"), files: None, key: PUBLIC_KEY.into() }
    }
}

pub struct Update { files: Files, tell: Box<dyn Fn(Json) + Send + Sync>, source: Source, now: Mutex<Now>, stop: AtomicBool }

impl Update {
    pub fn new(files: Files, tell: impl Fn(Json) + Send + Sync + 'static) -> Arc<Update> { Update::from(files, Source::real(), tell) }

    fn from(files: Files, source: Source, tell: impl Fn(Json) + Send + Sync + 'static) -> Arc<Update> {
        Arc::new(Update { files, tell: Box::new(tell), source, now: Mutex::new(Now { state: State::Idle, found: None, got: 0, why: None }), stop: AtomicBool::new(false) })
    }

    fn lock(&self) -> MutexGuard<'_, Now> { self.now.lock().unwrap_or_else(PoisonError::into_inner) }
    fn dir(&self) -> PathBuf { self.files.data().join("update") }
    fn image(&self, found: &Found) -> PathBuf { self.dir().join(format!("Parrot-{}.dmg", found.version)) }

    pub fn view(&self) -> Json {
        let n = self.lock();
        obj([("state", n.state.name().into()), ("mine", version().into()), ("version", n.found.as_ref().map(|f| f.version.clone()).into()),
            ("size", n.found.as_ref().map_or(0.0, |f| f.size as f64).into()), ("got", (n.got as f64).into()), ("why", n.why.map(Why::name).into())])
    }

    /// Moves to `doing`, runs `work` on its own thread, and ends in the state it returns, or in `back` with the reason. Does nothing while something else is running.
    fn run(self: &Arc<Update>, from: &[State], doing: State, back: State, work: impl FnOnce(&Update) -> Result<State, (Option<Why>, String)> + Send + 'static) {
        {
            let mut n = self.lock();
            if n.state.busy() || !from.is_empty() && !from.contains(&n.state) { return; }
            (n.state, n.why, n.got) = (doing, None, 0);
        }
        self.stop.store(false, Ordering::Relaxed);
        (self.tell)(self.view());
        let me = self.clone();
        std::thread::spawn(move || {
            let done = work(&me);
            {
                let mut n = me.lock();
                match &done { Ok(state) => n.state = *state, Err((why, _)) => (n.state, n.why) = (back, *why) }
            }
            if let Err((Some(why), detail)) = &done {
                Log::new(me.files.clone()).write(Level::Warn, "update.failed", &request_id().unwrap_or_default(), obj([("reason", why.name().into()), ("detail", detail.as_str().into())]));
            }
            (me.tell)(me.view());
        });
    }

    /// Looks for a new version.
    pub fn look(self: &Arc<Update>) {
        let back = if self.lock().found.is_some() { State::New } else { State::Idle };
        self.run(&[State::Idle, State::Latest, State::New], State::Looking, back, |me| {
            let news = read(&me.source.news, 100_000, &mut || true).map_err(|e| (Some(Why::Look), e.to_string()))?;
            let found = me.newest(&news).map_err(|e| (Some(Why::Look), e.to_string()))?;
            let state = if found.is_some() { State::New } else { State::Latest };
            me.lock().found = found;
            Ok(state)
        });
    }

    /// Reads `update.json`: `{"signed":"{\"version\":…}","signature":"…"}`. `None` if there is nothing newer for this Mac.
    fn newest(&self, news: &[u8]) -> io::Result<Option<Found>> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        let parse = |text: &str| Json::parse(text).map_err(|_| bad("couldn’t read the update info"));
        let news = parse(std::str::from_utf8(news).map_err(|_| bad("not text"))?)?;
        let signed = news.str("signed").unwrap_or("");
        if !is_signed(signed.as_bytes(), news.str("signature").unwrap_or(""), &self.source.key) { return Err(bad("the signature doesn’t match")); }
        let info = parse(signed)?;
        let numbers = |k: &str| info.str(k).filter(|v| !v.is_empty() && v.split('.').all(|n| n.parse::<u32>().is_ok())).ok_or_else(|| bad("not a version number"));
        let (new, least) = (numbers("version")?, numbers("macos")?);
        if version_order(new) <= version_order(&version()) || version_order(least) > version_order(&system()?) { return Ok(None); }
        let size = info.num("size").unwrap_or(0.0) as u64;
        let sha256 = info.str("sha256").filter(|h| h.len() == 64).ok_or_else(|| bad("no hash"))?;
        if size == 0 || size > BIGGEST { return Err(bad("unexpected size")); }
        let from = self.source.files.clone().unwrap_or_else(|| format!("{RELEASES}/download/v{new}"));
        Ok(Some(Found { url: format!("{from}/Parrot-{new}.dmg"), version: new.into(), sha256: sha256.into(), size }))
    }

    /// Downloads the new version. What has arrived stays, so stopping or a lost connection loses nothing.
    pub fn get(self: &Arc<Update>) {
        self.run(&[State::New], State::Getting, State::New, |me| {
            let found = me.lock().found.clone().ok_or((Some(Why::Get), "nothing to download".to_string()))?;
            replaceable().map_err(|e| (Some(Why::Place), e.to_string()))?;
            let text = |e: io::Error| (Some(if e.kind() == io::ErrorKind::StorageFull { Why::Space } else { Why::Get }), e.to_string());
            me.files.create_dir(&me.dir()).map_err(text)?;
            let image = me.image(&found);
            let here = std::fs::metadata(&image).or_else(|_| std::fs::metadata(part_of(&image))).map_or(0, |m| m.len());
            if me.files.free_space(&me.dir()).map_err(text)? + here < ROOM { return Err((Some(Why::Space), "not enough space".into())); }
            let mut told = 0;
            fetch_watched(&me.files, &Item { url: &found.url, sha256: &found.sha256, size: found.size }, &image, &mut |got| {
                // The UI needs only about a hundred steps
                if got >= told + found.size / 100 { told = got; me.lock().got = got; (me.tell)(me.view()); }
                !me.stop.load(Ordering::Relaxed)
            }).map_err(|e| match e.kind() {
                io::ErrorKind::Interrupted => (None, String::new()),
                io::ErrorKind::InvalidData => (Some(Why::Damaged), e.to_string()),
                _ => text(e),
            })?;
            Ok(State::Got)
        });
    }

    pub fn stop(&self) { self.stop.store(true, Ordering::Relaxed); }

    /// Unpacks the download, swaps the app, and has the new one open once this one quits. The UI quits when it hears `swapped`.
    /// If anything fails before the swap, the current app is untouched.
    pub fn swap(self: &Arc<Update>, in_front: bool) {
        self.run(&[State::Got], State::Swapping, State::New, move |me| {
            let found = me.lock().found.clone().ok_or((Some(Why::Swap), "nothing to install".to_string()))?;
            let app = replaceable().map_err(|e| (Some(Why::Place), e.to_string()))?;
            me.unpack(&found).and_then(|fresh| me.files.swap_app(&fresh, &app)).map_err(|e| (Some(Why::Swap), e.to_string()))?;
            Log::new(me.files.clone()).write(Level::Info, "update.swapped", &request_id().unwrap_or_default(), obj([("from", version().into()), ("to", found.version.as_str().into())]));
            open_later(&app, in_front).map_err(|e| (Some(Why::Swap), e.to_string()))?;
            Ok(State::Swapped)
        });
    }

    /// Copies the app out of the disk image and checks it.
    fn unpack(&self, found: &Found) -> io::Result<PathBuf> {
        let (fresh, opened) = (self.dir().join("Parrot.app"), self.dir().join("opened"));
        self.clear(&[&fresh, &opened])?;
        self.files.create_dir(&opened)?;
        run(Command::new(HDIUTIL).args(["attach", "-quiet", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(&opened).arg(self.image(found)))?;
        let copied = run(Command::new("/usr/bin/ditto").arg(opened.join("Parrot.app")).arg(&fresh));
        let _ = run(Command::new(HDIUTIL).args(["detach", "-quiet", "-force"]).arg(&opened));
        copied?;
        run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&fresh))?;
        Ok(fresh)
    }

    fn clear(&self, old: &[&Path]) -> io::Result<()> {
        for path in old {
            if path.symlink_metadata().is_err() { continue; }
            // Still mounted if the last try was cut off
            if path.ends_with("opened") { let _ = run(Command::new(HDIUTIL).args(["detach", "-quiet", "-force"]).arg(path)); }
            self.files.remove_dir_all(path)?;
        }
        Ok(())
    }

    /// Deletes the previous app and downloads that are no longer newer than this app. Call it at launch.
    pub fn tidy(&self) {
        let _ = self.clear(&[&self.dir().join("Parrot.app"), &self.dir().join("opened")]);
        for entry in std::fs::read_dir(self.dir()).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(old) = name.strip_prefix("Parrot-").and_then(|n| n.strip_suffix(".part").unwrap_or(n).strip_suffix(".dmg")) else { continue };
            if version_order(old) <= version_order(&version()) { let _ = self.files.remove_file(&entry.path()); }
        }
    }
}

const HDIUTIL: &str = "/usr/bin/hdiutil";

fn run(command: &mut Command) -> io::Result<String> {
    let out = command.stdin(Stdio::null()).output()?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()) }
    else { Err(io::Error::other(format!("{}: {}", command.get_program().to_string_lossy(), String::from_utf8_lossy(&out.stderr).trim()))) }
}

/// The macOS version, such as `15.4`
fn system() -> io::Result<String> { run(Command::new("/usr/bin/sw_vers").arg("-productVersion")) }

/// This app, if we may replace it. Fails when it runs from the disk image or when this user can't change the folder.
fn replaceable() -> io::Result<PathBuf> {
    let app = running_app().ok_or_else(|| io::Error::other("not running from an app"))?;
    can_change(&app)?;
    can_change(app.parent().unwrap_or(&app))?;
    Ok(app)
}

/// Opens the app after this program has quit. Behind other windows, unless we are in front now.
fn open_later(app: &Path, in_front: bool) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    // Lets tests swap the app without a window opening
    #[cfg(not(feature = "installed"))]
    if std::env::var_os("YTS_STAY").is_some() { return Ok(()); }
    const SCRIPT: &str = "n=0; while /bin/kill -0 \"$1\" 2>/dev/null && [ $n -lt 300 ]; do /bin/sleep 0.1; n=$((n+1)); done; exec /usr/bin/open $3 \"$2\"";
    Command::new("/bin/sh").args(["-c", SCRIPT, "sh", &std::process::id().to_string()]).arg(app).arg(if in_front { "" } else { "-g" })
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use parrot_core::hash::sha256;
    use parrot_core::signature::to_hex;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Duration;

    /// A folder that stands in for the release page, signed with a key made for this test.
    struct Page { files: Files, dir: PathBuf, key: String }

    impl Page {
        fn new(name: &str) -> Page {
            let files = Files::open().unwrap();
            let files = Files::sandbox(files.data().parent().unwrap(), name).unwrap();
            for old in ["page", "update"] { let old = files.data().join(old); if old.exists() { files.remove_dir_all(&old).unwrap(); } }
            let dir = files.create_dir(&files.data().join("page")).unwrap();
            run(Command::new("/usr/bin/openssl").args(["ecparam", "-genkey", "-name", "prime256v1", "-noout", "-out"]).arg(dir.join("key.pem"))).unwrap();
            let public = Command::new("/usr/bin/openssl").args(["ec", "-pubout", "-outform", "DER", "-in"]).arg(dir.join("key.pem")).output().unwrap().stdout;
            Page { files, key: to_hex(&public[public.len() - 65..]), dir }
        }
        fn publish(&self, version: &str, macos: &str, body: &[u8]) {
            self.files.write(&self.dir.join(format!("Parrot-{version}.dmg")), body).unwrap();
            let info = obj([("version", version.into()), ("macos", macos.into()), ("size", (body.len() as f64).into()), ("sha256", sha256(body).unwrap().into())]).to_string();
            self.files.write(&self.dir.join("info"), info.as_bytes()).unwrap();
            let signature = Command::new("/usr/bin/openssl").args(["dgst", "-sha256", "-sign"]).arg(self.dir.join("key.pem")).arg(self.dir.join("info")).output().unwrap().stdout;
            self.say(&info, &to_hex(&signature));
        }
        fn say(&self, signed: &str, signature: &str) { self.files.write(&self.dir.join("update.json"), obj([("signed", signed.into()), ("signature", signature.into())]).to_string().as_bytes()).unwrap(); }
        fn open(&self) -> (Arc<Update>, Receiver<Json>) {
            let (tell, heard) = channel();
            let from = format!("file://{}", self.dir.display());
            let tell = Mutex::new(tell);
            (Update::from(self.files.clone(), Source { news: format!("{from}/update.json"), files: Some(from), key: self.key.clone() }, move |v| { let _ = tell.lock().unwrap().send(v); }), heard)
        }
    }

    /// The state and the reason once the current work is done.
    fn end(heard: &Receiver<Json>) -> (String, String) {
        loop {
            let v = heard.recv_timeout(Duration::from_secs(20)).unwrap();
            if !["looking", "getting", "swapping"].contains(&v.str("state").unwrap()) { return (v.str("state").unwrap().into(), v.str("why").unwrap_or("").into()); }
        }
    }
    fn is(state: &str, why: &str) -> (String, String) { (state.into(), why.into()) }

    #[test]
    fn finds_only_newer_versions_for_this_mac() {
        let page = Page::new("update-look");
        let (u, heard) = page.open();
        u.look();
        assert_eq!(end(&heard), is("idle", "look"), "아직 올린 것이 없다");
        for (version, macos, state) in [("99.0.0", "15.4", "new"), (env!("CARGO_PKG_VERSION"), "15.4", "latest"), ("0.0.0", "15.4", "latest"), ("99.0.0", "999.0", "latest")] {
            page.publish(version, macos, b"image");
            u.look();
            assert_eq!(end(&heard), is(state, ""), "{version} {macos}");
        }
    }

    #[test]
    fn refuses_anything_we_did_not_sign() {
        let page = Page::new("update-sign");
        let (u, heard) = page.open();
        page.publish("99.0.0", "15.4", b"image");
        let good = Json::parse(&std::fs::read_to_string(page.dir.join("update.json")).unwrap()).unwrap();
        let (signed, signature) = (good.str("signed").unwrap(), good.str("signature").unwrap());
        for (text, mark) in [(signed.replace("99.0.0", "99.0.1").as_str(), signature), (signed, ""), (signed, "00")] {
            page.say(text, mark);
            u.look();
            assert_eq!(end(&heard), is("idle", "look"));
        }
        // Signed, but by another key
        let other = Page::new("update-sign-other");
        other.publish("99.0.0", "15.4", b"image");
        page.files.write(&page.dir.join("update.json"), &std::fs::read(other.dir.join("update.json")).unwrap()).unwrap();
        u.look();
        assert_eq!(end(&heard), is("idle", "look"));
        // Signed by us, but not with a version we could use as a file name
        for version in ["../9", "9.x", ""] { page.files.write(&page.dir.join("info"), b"").unwrap(); let info = obj([("version", version.into()), ("macos", "15.4".into())]).to_string();
            page.files.write(&page.dir.join("info"), info.as_bytes()).unwrap();
            let mark = Command::new("/usr/bin/openssl").args(["dgst", "-sha256", "-sign"]).arg(page.dir.join("key.pem")).arg(page.dir.join("info")).output().unwrap().stdout;
            page.say(&info, &to_hex(&mark));
            u.look();
            assert_eq!(end(&heard), is("idle", "look"));
        }
    }

    #[test]
    fn a_test_program_outside_an_app_is_never_replaced() {
        let page = Page::new("update-place");
        let (u, heard) = page.open();
        page.publish("99.0.0", "15.4", b"image");
        u.look();
        assert_eq!(end(&heard), is("new", ""));
        u.swap(true); // nothing downloaded yet, so nothing happens
        u.get();
        assert_eq!(end(&heard), is("new", "place"));
        assert!(!u.dir().exists());
    }

    #[test]
    fn tidies_old_downloads_and_keeps_newer_ones() {
        let page = Page::new("update-tidy");
        let (u, _heard) = page.open();
        page.files.create_dir(&u.dir().join("Parrot.app/Contents")).unwrap();
        for name in ["Parrot-0.0.0.dmg", "Parrot-0.0.0.dmg.part", "Parrot-99.0.0.dmg.part", "other.txt"] { page.files.write(&u.dir().join(name), b"").unwrap(); }
        u.tidy();
        let mut left: Vec<_> = std::fs::read_dir(u.dir()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["Parrot-99.0.0.dmg.part", "other.txt"]);
    }
}
