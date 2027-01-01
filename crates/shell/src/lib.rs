//! Everything in the app except the UI: talking to the worker, remembering settings, and connecting to Claude Code.
//!
//! The Swift app (swift/) calls the C functions below.
//! All text passed through them is UTF-8 JSON. Keep names and signatures in sync with swift/Sources/CShell/include/parrot_shell.h.
mod bridge;
mod connect;
mod settings;
mod update;

use bridge::{Bridge, Event};
use connect::Connection;
use settings::Settings;
use update::Update;
use std::ffi::{c_char, c_int, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::link::{url_of, video_id};
use parrot_core::log::{request_id, Level, Log};

struct Shell { files: Files, settings: Mutex<Settings>, bridge: OnceLock<Arc<Bridge>>, update: OnceLock<Arc<Update>>, failures: AtomicU32 }

static SHELL: OnceLock<Shell> = OnceLock::new();

/// Path of the font the UI uses
fn font() -> PathBuf {
    #[cfg(not(feature = "installed"))]
    return PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/Pretendard.woff2"));
    #[cfg(feature = "installed")]
    return std::env::current_exe().unwrap_or_default().with_file_name("../Resources/Pretendard.woff2");
}

/// Logs a failure in the UI code. Stops after 20 entries so a repeating error doesn't fill the log.
fn screen_failed(files: &Files, count: &AtomicU32, text: &str) {
    if count.fetch_add(1, Ordering::Relaxed) >= 20 { return; }
    let detail: String = text.chars().take(300).collect();
    Log::new(files.clone()).write(Level::Error, "screen.failed", &request_id().unwrap_or_default(), obj([("detail", detail.into())]));
}

/// If the copied text is a single YouTube video link that hasn't been filled in before, returns a short link for the link field. The same link is never filled in twice.
fn fresh_link(settings: &Settings, text: &str) -> Option<String> {
    let id = video_id(text).ok()?;
    let url = url_of(&id);
    if settings.get("link") == Some(url.as_str().into()) { return None; }
    settings.set("link", url.into());
    // The field is narrow, so use the short form
    Some(format!("https://youtu.be/{id}"))
}

fn text(p: *const c_char) -> String {
    if p.is_null() { return String::new(); }
    // SAFETY: the caller passes a null-terminated string that outlives the call
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn give(text: String) -> *mut c_char { CString::new(text.replace('\0', "")).map_or(std::ptr::null_mut(), CString::into_raw) }

/// Sets up file locations and, in dev builds, blocks writes outside `.dev/`. Call this first, before using any other macOS feature.
/// Returns NULL on success, or the reason for the failure.
#[no_mangle]
pub extern "C" fn parrot_open() -> *mut c_char {
    let opened = Files::open().and_then(|files| {
        // Keep the settings and temp files macOS makes for each app inside .dev/ too, not in the user's home folder
        #[cfg(not(feature = "installed"))]
        std::env::set_var("CFFIXED_USER_HOME", files.create_dir(&files.data().join("home"))?);
        Ok(files)
    });
    match opened {
        Ok(files) => { let _ = SHELL.set(Shell { settings: Mutex::new(Settings::open(&files)), files, bridge: OnceLock::new(), update: OnceLock::new(), failures: AtomicU32::new(0) }); std::ptr::null_mut() }
        Err(e) => give(e.to_string()),
    }
}

/// Connects to the worker and starts listening. Events and answers arrive at `on_event` on another thread.
#[no_mangle]
pub extern "C" fn parrot_start(on_event: extern "C" fn(*const c_char)) {
    let Some(shell) = SHELL.get() else { return };
    let tell = move |event| {
        let json = match event {
            Event::Link(tries) => obj([("event", "link".into()), ("tries", tries.into())]),
            Event::News(name, data) => obj([("event", "news".into()), ("name", name.into()), ("data", data)]),
            Event::Answer(id, result, error) => obj([("event", "answer".into()), ("id", id.into()), ("result", result), ("error", error)]),
        };
        if let Ok(line) = CString::new(json.to_string()) { on_event(line.as_ptr()); }
    };
    shell.bridge.get_or_init(|| Bridge::start(shell.files.clone(), tell));
    let update = shell.update.get_or_init(|| Update::new(shell.files.clone(), move |view| tell(Event::News("update.changed".into(), view)))).clone();
    std::thread::spawn(move || update.tidy());
}

/// Sends a request to the worker, which defines method and params. The answer arrives at `on_event`.
#[no_mangle]
pub extern "C" fn parrot_ask(id: f64, method: *const c_char, params: *const c_char) {
    let Some(bridge) = SHELL.get().and_then(|s| s.bridge.get()) else { return };
    bridge.ask(&obj([("id", id.into()), ("method", text(method).into()), ("params", Json::parse(&text(params)).unwrap_or(Json::Null))]));
}

#[no_mangle]
pub extern "C" fn parrot_front(yes: c_int) {
    if let Some(b) = SHELL.get().and_then(|s| s.bridge.get()) { b.in_front.store(yes != 0, Ordering::Relaxed); }
}

/// Work that finishes right away without the worker. Takes `{"do":"…"}` and returns the answer.
#[no_mangle]
pub extern "C" fn parrot_do(request: *const c_char) -> *mut c_char {
    let Some(shell) = SHELL.get() else { return std::ptr::null_mut() };
    let ask = Json::parse(&text(request)).unwrap_or(Json::Null);
    give(shell.act(&ask).to_string())
}

/// Frees a returned string once the caller is done with it.
///
/// # Safety
/// Pass only a pointer returned by `parrot_open` or `parrot_do`, and only once.
#[no_mangle]
pub unsafe extern "C" fn parrot_free(text: *mut c_char) {
    // SAFETY: only pointers made by `give` get here
    if !text.is_null() { drop(unsafe { CString::from_raw(text) }); }
}

impl Shell {
    fn act(&self, ask: &Json) -> Json {
        let settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let word = |k: &str| ask.str(k).unwrap_or("");
        let connection = Connection { files: &self.files, settings: &settings, parrot: std::env::current_exe().unwrap_or_default().with_file_name("parrot") };
        // Current state of the connection. `failed` if what was just tried didn't work
        let view = |did: &str, done: std::io::Result<()>| {
            if let Err(e) = &done { eprintln!("couldn’t change the connection: {e}"); }
            connection.view(if done.is_ok() { did } else { "failed" })
        };
        let path = |p: PathBuf| Json::from(p.to_string_lossy().into_owned());
        match word("do") {
            "paths" => obj([("data", path(self.files.data().to_path_buf())), ("home", std::env::var("HOME").unwrap_or_default().into()), ("font", path(font())),
                ("skill", path(self.files.skills().join(parrot_core::skill::NAME))), ("version", parrot_core::client::version().into()), ("installed", cfg!(feature = "installed").into())]),
            "connection" => view("", Ok(())),
            "connect" => view("on", connection.turn_on(word("mark"))),
            "disconnect" => view("off", connection.turn_off()),
            "renew" => view("renewed", connection.renew(word("mark"))),
            "later" => { connection.later(word("mark")); Json::Null }
            "used" => { if let Ok(id) = video_id(word("url")) { settings.set("link", url_of(&id).into()); } Json::Null }
            "copied" => obj([("short", fresh_link(&settings, word("text")).into())]),
            "setting.get" => obj([("value", settings.get(word("name")).unwrap_or(Json::Null))]),
            "setting.set" => { settings.set(word("name"), ask.get("value").cloned().unwrap_or(Json::Null)); Json::Null }
            // Updating the app. How it goes arrives as `update.changed`
            "update.look" | "update.get" | "update.stop" | "update.swap" => {
                if let Some(u) = self.update.get() {
                    match word("do") { "update.look" => u.look(), "update.get" => u.get(), "update.stop" => u.stop(), _ => u.swap(ask.get("front") == Some(&Json::Bool(true))) }
                }
                Json::Null
            }
            // The newest log file
            "newest-log" => {
                let logs = std::fs::read_dir(self.files.data().join("logs")).into_iter().flatten().flatten().map(|e| e.path());
                obj([("path", logs.filter(|p| p.extension().is_some_and(|e| e == "jsonl")).max().map(path).into())])
            }
            "log" => { screen_failed(&self.files, &self.failures, word("text")); Json::Null }
            _ => Json::Null,
        }
    }
}
