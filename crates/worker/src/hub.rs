//! Owns the queue and the connections. Takes requests, puts videos in the queue and transcribes them one at a time.
//!
//! This file has the shared state, the connections, request dispatch and the decision when to quit. The rest is split by job under `hub/`.
mod line;
mod model;
mod run;
mod shelf;
mod tidy;
#[cfg(test)]
mod tests;

use line::next_order;
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use crate::jobs::{From, Job, Jobs, State};
use crate::library::{Entry, Library};
use crate::tool::Tool;
use crate::youtube::Video;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::link;
use parrot_core::log::{request_id, Level, Log};
use parrot_core::model::MODEL_NAME;
use parrot_core::time;

/// How long to keep going after the caller is gone. Leaves time for the app to drop and reconnect
const LINGER: Duration = Duration::from_secs(4);

/// Only the app may change the queue and the setup. This guards against mistakes by the AI
const APP_ONLY: [&str; 7] = ["job.move", "job.stop", "job.retry", "script.rename", "script.restore", "setup.download", "library.set"];

pub struct Hub {
    pub files: Files,
    pub log: Log,
    jobs: Jobs,
    tool: Tool,
    state: Mutex<Inside>,
    wake: Condvar,
    /// Held while a transcript is saved, so the library can't change meanwhile. Lock it before `state`
    saving: Mutex<()>,
}

struct Inside {
    /// Transcripts are being moved to another folder. The worker doesn't quit until that is done
    moving: bool,
    jobs: Vec<Job>,
    now: Option<Now>,
    people: HashMap<u64, Person>,
    /// Shutting down: no new connections are accepted
    closing: bool,
    /// When the app was last connected, and when anyone was
    app_seen: Instant,
    anyone_seen: Instant,
    library: Library,
    /// Videos that were checked but are not in the queue yet
    checked: HashMap<String, Video>,
    /// The library folder can't be found
    lost: bool,
    /// The failure to move set-aside transcripts is already in the log
    stuck: bool,
    /// Transcripts sent to the Trash, written back under the same name on undo. Only recent ones are kept
    trashed: Vec<Trashed>,
    /// Whether the model is downloading, and why it stopped
    getting: bool,
    get_failed: Option<Why>,
}

/// A transcript sent to the Trash. `undo` is the number used to ask for it back
struct Trashed { undo: u64, path: PathBuf, bytes: Vec<u8> }

/// The video being downloaded or transcribed now
struct Now {
    id: String,
    stop: Arc<Stop>,
    progress: f64,
    /// When transcription started and the position (seconds) it started from. Used to estimate the time left
    begin: Instant,
    first: Option<f64>,
    /// The language changed midway, so start over once this run stops
    again: bool,
    /// Finished without replacing the transcript that was already there
    kept: bool,
    /// YouTube refused, and we are waiting to send the same request again
    retrying: bool,
}

struct Person {
    app: bool,
    watching: bool,
    tell: Sender<Json>,
    /// Stops the link check this client is waiting for when the connection drops
    stop: Arc<Stop>,
}

/// The transcript a request points at. Files whose link was removed are found by path
#[derive(Clone, Copy)]
enum Which<'a> { Path(&'a str), Id(&'a str) }

impl Inside {
    fn new(jobs: Vec<Job>) -> Inside {
        let now = Instant::now();
        Inside {
            moving: false,
            jobs,
            now: None,
            people: HashMap::new(),
            closing: false,
            app_seen: now,
            anyone_seen: now,
            library: Library::default(),
            checked: HashMap::new(),
            lost: false,
            stuck: false,
            trashed: Vec::new(),
            getting: false,
            get_failed: None,
        }
    }

    fn place_of(&self, id: &str) -> Option<usize> { self.jobs.iter().position(|j| j.video.id == id) }
    fn job(&self, id: &str) -> Option<&Job> { self.jobs.iter().find(|j| j.video.id == id) }
    /// The current run, if it is for this video
    fn doing(&self, id: &str) -> Option<&Now> { self.now.as_ref().filter(|n| n.id == id) }
    fn doing_mut(&mut self, id: &str) -> Option<&mut Now> { self.now.as_mut().filter(|n| n.id == id) }

    fn script(&self, which: Which) -> Option<Entry> {
        match which { Which::Path(path) => self.library.at(path), Which::Id(id) => self.library.find(id) }
    }

    /// Sends an event to everyone watching
    fn tell(&self, news: &str, body: Json) {
        let line = obj([("news", news.into()), ("data", body)]);
        for p in self.people.values().filter(|p| p.watching) { let _ = p.tell.send(line.clone()); }
    }
    fn tell_job(&self, job: &Job) { self.tell("job.changed", self.view(job)); }
    fn tell_library(&self) { self.tell("library.changed", Json::Null); }

    /// A job as the UI and the AI see it
    fn view(&self, job: &Job) -> Json {
        let now = self.doing(&job.video.id);
        let Json::Obj(mut items) = job.to_json() else { return Json::Null };
        items.retain(|(k, _)| k != "requestId");
        items.push(("progress".into(), now.map_or(0.0, |n| n.progress).into()));
        items.push(("failure".into(), job.error.map(Why::to_json).into()));
        items.push(("retrying".into(), now.is_some_and(|n| n.retrying).into()));
        items.push(("left".into(), self.left(job).into()));
        Json::Obj(items)
    }
    fn line(&self) -> Json { self.jobs.iter().map(|j| self.view(j)).collect::<Vec<_>>().into() }

    /// Rough time (seconds) until this job is done, including the videos ahead of it.
    fn left(&self, job: &Job) -> f64 {
        // Transcribing 5 minutes took 70 to 89 seconds on the development Mac. Downloading and loading the model are added separately
        const RATE: f64 = 0.28;
        const START: f64 = 20.0;
        let one = |j: &Job| match self.doing(&j.video.id) {
            Some(n) if j.state == State::Transcribing => {
                let done = n.progress - n.first.unwrap_or(0.0);
                let rate = if done > 60.0 { n.begin.elapsed().as_secs_f64() / done } else { RATE };
                (j.video.seconds - n.progress).max(0.0) * rate
            }
            _ => j.video.seconds * RATE + START,
        };
        self.jobs.iter().filter(|j| j.state != State::Failed && j.order <= job.order).map(one).sum::<f64>()
    }
}

impl Hub {
    pub fn new(files: Files, log: Log) -> std::io::Result<Hub> {
        let jobs = Jobs::new(files.clone());
        let (mut list, broken) = jobs.load()?;
        for id in broken {
            log.write(Level::Warn, "job.broken", &request_id()?, obj([("file", id.as_str().into())]));
            if !link::is_video_id(&id) || list.iter().any(|j| j.video.id == id) { continue; }
            // We can't tell what it was, so show it as failed and let the user retry or remove it
            let job = Job {
                video: Video { title: id.clone(), id, channel: String::new(), seconds: 0.0, uploaded: String::new() },
                state: State::Failed,
                order: next_order(&list),
                from: From::App,
                language: None,
                redo: false,
                error: Some(Why::Unknown),
                failed_at: Some(time::now_millis() as f64),
                request: request_id()?,
            };
            jobs.save(&job)?;
            list.push(job);
        }
        for job in &mut list {
            if job.state == State::Failed { continue; }
            if job.state != State::Waiting {
                log.write(Level::Info, "job.resumed", &job.request, obj([("videoId", job.video.id.as_str().into()), ("was", job.state.name().into())]));
            }
            job.state = State::Waiting;
        }
        let tool = Tool::new(files.clone(), log.clone());
        if let Err(e) = tool.unpack() { log.write(Level::Error, "tool.missing", &request_id()?, obj([("detail", e.to_string().into())])); }
        Ok(Hub { files, log, jobs, tool, state: Mutex::new(Inside::new(list)), wake: Condvar::new(), saving: Mutex::default() })
    }

    fn lock(&self) -> MutexGuard<'_, Inside> { self.state.lock().unwrap_or_else(PoisonError::into_inner) }

    // ── Connections ──

    /// Accepts the first greeting. Refuses when shutting down or when this worker is older than the caller.
    pub fn join(&self, person: u64, app: bool, version: &str, tell: Sender<Json>) -> Result<(), Why> {
        let mine = parrot_core::client::version();
        let mut s = self.lock();
        if s.closing { return Err(Why::Replaced); }
        // Make way for a newer version, but keep working when an older app calls. Otherwise the two would keep restarting each other
        if parrot_core::client::version_order(version) > parrot_core::client::version_order(&mine) {
            s.closing = true;
            self.log.write(Level::Info, "worker.replaced", &request_id().unwrap_or_default(), obj([("from", mine.into()), ("to", version.into())]));
            self.wake.notify_all();
            return Err(Why::Replaced);
        }
        s.people.insert(person, Person { app, watching: false, tell, stop: Arc::default() });
        self.wake.notify_all();
        Ok(())
    }

    /// The connection dropped. `leave` follows once the current request is done.
    pub fn hang_up(&self, person: u64) { if let Some(p) = self.lock().people.get(&person) { p.stop.stop(); } }

    pub fn leave(&self, person: u64) {
        let mut s = self.lock();
        let now = Instant::now();
        let Some(p) = s.people.remove(&person) else { return };
        s.anyone_seen = now;
        if p.app { s.app_seen = now; }
    }

    // ── Requests ──

    pub fn call(&self, person: u64, method: &str, params: &Json) -> Result<Json, Fail> {
        let (app, stop) = self.lock().people.get(&person).map_or((false, Arc::default()), |p| (p.app, p.stop.clone()));
        if !app && APP_ONLY.contains(&method) { return fail(Why::AppOnly, method); }
        let from = if app { From::App } else { From::Ai };
        let id = || match params.str("videoId") { Some(id) if link::is_video_id(id) => Ok(id), _ => fail(Why::NotFound, "영상 번호가 이상해요") };
        let which = || match params.str("path") { Some(path) => Ok(Which::Path(path)), None => id().map(Which::Id) };
        let whole = |key: &str, or: usize| params.num(key).map_or(or, |n| n as usize);
        match method {
            "video.check" => self.check(params.str("url").unwrap_or(""), &stop),
            "job.add" => self.add(id()?, from, params.str("language"), &stop),
            "job.list" => Ok(self.lock().line()),
            "job.read" => self.read_parts(id()?),
            "job.move" => self.move_to(id()?, params.str("before")),
            "job.retry" => self.retry(id()?, &stop),
            "job.stop" => self.drop_job(id()?),
            "watch" => {
                if let Some(p) = self.lock().people.get_mut(&person) { p.watching = true; }
                Ok(Json::Null)
            }
            "script.list" => self.list_scripts(whole("limit", usize::MAX)),
            "script.search" => self.search_scripts(params.str("query").unwrap_or(""), whole("places", 5), whole("limit", usize::MAX)),
            "script.read" => self.read_script(which()?),
            "script.trash" => self.trash(which()?),
            "script.restore" => self.restore(params.num("undo").unwrap_or(0.0) as u64),
            "script.rename" => self.rename(which()?, params.str("title").unwrap_or("")),
            // There is only one model for now, so just check that it is a known one
            "script.redo" if params.str("model").is_some_and(|m| m != MODEL_NAME) => fail(Why::BadRequest, "모르는 모델이에요"),
            "script.redo" => self.redo(id()?, from, params.str("language"), &stop),
            "setup.status" => Ok(self.setup_view(&self.lock())),
            "setup.download" => Ok(self.start_setup()),
            "library.set" => self.move_library(params.str("path").unwrap_or(""), params.get("move") == Some(&Json::Bool(true))),
            _ => fail(Why::BadRequest, format!("모르는 부탁이에요: {method}")),
        }
    }

    /// A job file couldn't be written or removed. Transcription goes on; only log it
    fn note_unsaved(&self, job: &Job, e: &std::io::Error) {
        self.log.write(Level::Error, "job.unsaved", &job.request, obj([("detail", e.to_string().into())]));
    }

    // ── Quitting ──

    pub fn is_moving(&self) -> bool { self.lock().moving }

    /// Called every 0.5 seconds. `true` when it is fine to quit
    pub fn may_quit(&self) -> bool {
        let mut s = self.lock();
        let now = Instant::now();
        if s.closing {
            // Stop at once while downloading or waiting to retry; what was downloaded is kept. While transcribing, save the current chunk first
            let writing = |id: &str| s.job(id).is_some_and(|j| j.state == State::Transcribing);
            if let Some(n) = s.now.as_ref().filter(|n| !writing(&n.id)) { n.stop.stop(); }
            return s.now.is_none() && !s.moving;
        }
        if s.people.values().any(|p| p.app) { s.app_seen = now; }
        if !s.people.is_empty() { s.anyone_seen = now; }
        // Without the app, stop the videos it asked for and resume them next time
        let from_ai = |id: &str| s.job(id).is_some_and(|j| j.from == From::Ai);
        if let Some(n) = s.now.as_ref().filter(|n| now - s.app_seen > LINGER && !from_ai(&n.id)) { n.stop.stop(); }
        if now - s.app_seen > LINGER { s.getting = false; }
        let work_left = s.moving || s.now.is_some() || s.jobs.iter().any(|j| j.from == From::Ai && j.state != State::Failed);
        if work_left || now - s.anyone_seen < LINGER { return false; }
        s.closing = true;
        self.wake.notify_all();
        true
    }
}

/// Keeps the Mac from idle sleep while alive. caffeinate also exits if the worker dies.
struct StayAwake(Option<Child>);

impl StayAwake {
    fn start() -> StayAwake {
        let mut awake = Command::new("/usr/bin/caffeinate");
        awake.args(["-i", "-w", &std::process::id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        StayAwake(awake.spawn().ok())
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        let Some(child) = &mut self.0 else { return };
        let _ = child.kill();
        let _ = child.wait();
    }
}
