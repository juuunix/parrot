//! Which models there are, which one is in use and what a video still needs. Downloads them, but only ones someone asked for.
use super::line::{after_now, order_at};
use super::shelf::done;
use super::{Hub, Inside, StayAwake};
use crate::fail::{fail, Fail, Why};
use crate::jobs::{Engine, From, Job, State};
use crate::setup::{self, File};
use std::collections::HashSet;
use std::sync::PoisonError;
use std::time::{Duration, Instant};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::log::{request_id, Level};
use parrot_core::model::{pack_for, LID, MODEL, PACKS, TOOL, VAD};

/// A download someone asked for. It stays here with the reason if it fails
pub(super) struct Want {
    items: Vec<File>,
    /// The model to use from then on. `None` if it is only for a video
    switch: Option<Engine>,
    from: From,
    /// Videos that someone said yes for
    agreed: Vec<String>,
    /// Videos it was cancelled for. They ask again, while the download goes on for the others
    declined: Vec<String>,
    failed: Option<Why>,
}

/// What a video can't be transcribed without
pub(super) struct Need {
    pub items: Vec<File>,
    /// The languages it is missing for
    languages: Vec<String>,
    engine: Engine,
    /// TinyASR has no model for one of the languages, so the user may choose Whisper instead
    swap: bool,
}

/// Which model files are on this Mac. Looked up once for the whole queue, because every video asks for several of them
pub(super) struct Models {
    here: HashSet<&'static str>,
    /// The model for the next video
    pub engine: Engine,
}

/// The languages of a video, as far as we know them
fn spoken(job: &Job) -> Vec<&str> { match &job.language { Some(l) => vec![l], None => job.runs.iter().map(|r| r.language.as_str()).collect() } }

/// Whether two lists have a file in common
fn overlap(a: &[File], b: &[File]) -> bool { a.iter().any(|i| b.iter().any(|o| o.0 == i.0)) }

impl Want {
    fn is_coming(&self) -> bool { self.failed.is_none() }
}

impl Models {
    /// Whoever had Whisper before there was a choice keeps it
    fn new(files: &Files) -> Models {
        let here = [VAD, LID, MODEL, TOOL].into_iter().chain(PACKS.iter().map(|p| p.file)).filter(|f| setup::have(files, f)).map(|f| f.0).collect();
        let mut models = Models { here, engine: Engine::Tiny };
        let chosen = std::fs::read_to_string(files.data().join("model.json")).ok().and_then(|t| Engine::from_name(Json::parse(&t).ok()?.str("model")?));
        models.engine = chosen.into_iter().chain([Engine::Whisper, Engine::Tiny]).find(|e| models.is_ready(*e)).unwrap_or(Engine::Tiny);
        models
    }

    fn have(&self, file: &File) -> bool { self.here.contains(file.0) }

    fn is_ready(&self, engine: Engine) -> bool {
        self.have(&VAD) && self.have(&TOOL) && match engine { Engine::Whisper => self.have(&MODEL), Engine::Tiny => self.have(&LID) && PACKS.iter().any(|p| self.have(&p.file)) }
    }
    pub(super) fn any(&self) -> bool { self.is_ready(Engine::Tiny) || self.is_ready(Engine::Whisper) }

    /// `None` if the video can be transcribed, as far as we know its languages
    pub(super) fn need(&self, job: &Job) -> Option<Need> {
        let engine = job.model.unwrap_or(self.engine);
        let (mut items, mut languages, mut swap) = (vec![VAD], Vec::new(), false);
        // Someone who already had Whisper gets this small one along the way, but nothing is downloaded for an AI without asking
        if job.language.is_none() && job.runs.is_empty() && (engine == Engine::Tiny || job.from == From::Ai) { items.push(LID); }
        if engine == Engine::Whisper { items.push(MODEL); } else {
            for l in spoken(job) {
                if languages.iter().any(|o| o == l) { continue; }
                match pack_for(l) {
                    Some(p) if self.have(&p.file) => continue,
                    Some(p) => if !items.iter().any(|i| i.0 == p.file.0) { items.push(p.file); },
                    None => swap = true,
                }
                languages.push(l.to_string());
            }
        }
        if swap {
            languages.retain(|l| pack_for(l).is_none());
            items = vec![VAD, MODEL];
        }
        items.retain(|i| !self.have(i));
        (swap || !items.is_empty()).then_some(Need { items, languages, engine, swap })
    }
}

impl Inside {
    pub(super) fn models(&self) -> Models { Models::new(&self.files) }

    fn model_of(&self, engine: Engine) -> File { match engine { Engine::Whisper => MODEL, Engine::Tiny => pack_for(self.mac).unwrap_or(&PACKS[1]).file } }

    /// Everything needed to start using a model
    fn items_of(&self, engine: Engine) -> Vec<File> {
        let mut items = vec![VAD, LID, self.model_of(engine)];
        // Leave it out once it is there, so that changing models later shows only the size of the model
        if !setup::have(&self.files, &TOOL) { items.push(TOOL); }
        items
    }

    /// The download that gets what this video needs
    fn want_for(&self, id: &str, need: &Need) -> Option<&Want> {
        if need.swap { return None; }
        let gets = |w: &&Want| overlap(&need.items, &w.items) && !w.declined.iter().any(|d| d == id);
        self.wants.iter().filter(|w| w.is_coming()).find(gets).or_else(|| self.wants.iter().find(gets))
    }
    /// A download that is on its way for someone, whether or not it was cancelled for this video
    fn coming_mut(&mut self, need: &Need) -> Option<&mut Want> { self.wants.iter_mut().find(|w| w.is_coming() && overlap(&need.items, &w.items)) }
    pub(super) fn is_coming(&self, id: &str, need: &Need) -> bool { self.want_for(id, need).is_some_and(Want::is_coming) }

    /// Whether the videos behind this one wait for its model. The user just asked for it to be done again with that model
    pub(super) fn holds_the_line(&self, job: &Job, need: &Need) -> bool { job.redo && need.engine == Engine::Whisper && self.is_coming(&job.video.id, need) }

    pub(super) fn need_view(&self, id: &str, need: &Need) -> Json {
        let want = self.want_for(id, need);
        let items = want.map_or(&need.items, |w| &w.items);
        let state = match want { Some(w) if w.is_coming() => "downloading", Some(_) => "stopped", None => "none" };
        let model = if need.swap { Engine::Whisper } else { need.engine };
        let list = |show: fn(&str) -> &str| need.languages.iter().map(|l| Json::from(show(l))).collect::<Vec<_>>();
        obj([("state", state.into()), ("model", model.name().into()), ("swap", need.swap.into()),
            ("languages", list(|l| l).into()), ("names", list(parrot_core::lang::name).into()),
            ("size", setup::size_of(items).into()), ("got", setup::got_of(&self.files, items).into()), ("failure", want.and_then(|w| w.failed).map(Why::to_json).into())])
    }

    pub(super) fn setup_view(&self) -> Json {
        let models = self.models();
        let (ready, now) = (models.any(), models.engine);
        let want = self.wants.iter().rev().find(|w| w.switch.is_some());
        // Before there is any model, go on with the one that was being downloaded
        let begun = !ready && setup::got_of(&self.files, &[MODEL]) > 0;
        let target = want.and_then(|w| w.switch).unwrap_or(if begun { Engine::Whisper } else { now });
        let items = self.items_of(target);
        let got = setup::got_of(&self.files, &items);
        let coming = want.is_some_and(Want::is_coming);
        let state = if coming { "downloading" } else if want.is_some() { "stopped" } else if ready { "ready" } else if got > 0 { "stopped" } else { "none" };
        let model = |e: Engine| obj([("name", e.name().into()), ("size", setup::size_of(&self.items_of(e)).into()), ("ready", models.is_ready(e).into()),
            ("begun", (setup::got_of(&self.files, &[self.model_of(e)]) > 0).into())]);
        obj([("ready", ready.into()), ("state", state.into()), ("use", now.name().into()), ("target", target.name().into()), ("language", self.mac.into()),
            ("size", setup::size_of(&items).into()), ("got", got.into()), ("failure", want.and_then(|w| w.failed).map(Why::to_json).into()),
            ("models", [Engine::Tiny, Engine::Whisper].map(model).to_vec().into()), ("library", self.files.library().to_string_lossy().into_owned().into())])
    }

    pub(super) fn tell_setup(&self) { self.tell("setup.changed", self.setup_view()); }
    fn tell_needs(&self) {
        let models = self.models();
        for j in self.jobs.iter().filter(|j| j.state == State::Waiting && models.need(j).is_some()) { self.tell("job.changed", self.view_with(&models, j)); }
    }

    /// Drops downloads that no one waits for any more, for example because the video was removed.
    /// A video from an AI counts only if the user said yes for that very video
    pub(super) fn drop_unused_wants(&mut self) {
        let models = self.models();
        let waiting: Vec<(String, From, Vec<File>)> = self.jobs.iter().filter_map(|j| Some((j.video.id.clone(), j.from, models.need(j)?.items))).collect();
        self.wants.retain(|w| w.switch.is_some() || waiting.iter().any(|(id, from, items)| {
            (*from == From::App || w.agreed.contains(id)) && !w.declined.contains(id) && overlap(items, &w.items)
        }));
    }
    /// Stays with the model in use. A video may still be waiting for the same download
    fn drop_switch(&mut self) {
        for w in &mut self.wants { w.switch = None; }
        self.drop_unused_wants();
    }
    /// Without the app, stop what it asked for. What was downloaded is kept
    pub(super) fn drop_app_wants(&mut self) { self.wants.retain(|w| w.from == From::Ai); }

    fn want(&mut self, items: Vec<File>, switch: Option<Engine>, from: From, agreed: Vec<String>) {
        self.wants.retain(Want::is_coming);
        if switch.is_some() { self.drop_switch(); }
        self.wants.push(Want { items, switch, from, agreed, declined: Vec::new(), failed: None });
    }
}

impl Hub {
    fn choose(&self, engine: Engine) -> Result<(), Fail> {
        Ok(self.files.write(&self.files.data().join("model.json"), format!("{}\n", obj([("model", engine.name().into())])).as_bytes())?)
    }

    /// The state of the models. `languages` are the ones set on this Mac, in order; the first one we have a model for comes with TinyASR
    pub(super) fn setup(&self, params: &Json) -> Json {
        let mut s = self.lock();
        let set = params.get("languages").and_then(Json::as_arr).unwrap_or(&[]);
        let found = set.iter().filter_map(Json::as_str).filter_map(|l| {
            let code = match l.split(['-', '_']).next().unwrap_or(l) { "nb" | "nn" => "no", c => c };
            pack_for(code)?.languages.iter().find(|o| **o == code)
        }).next();
        if !set.is_empty() { s.mac = found.copied().unwrap_or("en"); }
        s.setup_view()
    }

    /// Switches to a model, downloading it first if needed. Until then the old one stays in use
    pub(super) fn use_model(&self, name: &str) -> Result<Json, Fail> {
        let Some(engine) = Engine::from_name(name) else { return fail(Why::BadRequest, "unknown model") };
        let mut s = self.lock();
        if s.models().is_ready(engine) {
            self.choose(engine)?;
            s.drop_switch();
        } else if !s.wants.iter().any(|w| w.switch == Some(engine) && w.is_coming()) {
            let items = s.items_of(engine);
            s.want(items, Some(engine), From::App, Vec::new());
        }
        self.wake.notify_all();
        s.tell_setup();
        s.tell_needs();
        Ok(s.setup_view())
    }

    pub(super) fn cancel_model(&self) -> Json {
        let mut s = self.lock();
        s.drop_switch();
        s.tell_setup();
        s.tell_needs();
        s.setup_view()
    }

    /// The user agreed to download what this video needs
    pub(super) fn allow(&self, id: &str, from: From) -> Result<Json, Fail> {
        let mut s = self.lock();
        let Some(at) = s.place_of(id) else {
            drop(s);
            // An AI that was cut off runs the same command again. By then the video may be done
            let found = if from == From::Ai { self.script_of(id).1 } else { None };
            return found.map_or_else(|| fail(Why::NotWaiting, "not in the queue"), |entry| Ok(done(&entry, &self.files)));
        };
        if let Some(need) = s.models().need(&s.jobs[at]) {
            if need.swap {
                s.jobs[at].model = Some(Engine::Whisper);
                self.jobs.save(&s.jobs[at])?;
            }
            if need.items.is_empty() { self.to_next(&mut s, &[id.to_string()]); }
            else if let Some(w) = s.coming_mut(&need) {
                w.agreed.push(id.to_string());
                w.declined.retain(|d| d != id);
                // It goes on without the app then
                if from == From::Ai { w.from = From::Ai; }
            } else { s.want(need.items, None, from, vec![id.to_string()]); }
        }
        self.wake.notify_all();
        let Some(job) = s.job(id) else { return Ok(Json::Null) };
        s.tell_job(job);
        s.tell_needs();
        Ok(s.view(job))
    }

    /// Cancels the download for this video and asks again. It goes on if another video waits for it or if it also changes the model in use
    pub(super) fn disallow(&self, id: &str) -> Result<Json, Fail> {
        let mut s = self.lock();
        let Some(at) = s.place_of(id) else { return fail(Why::NotWaiting, "not in the queue") };
        // The download may have finished just before the user stopped it
        let Some(need) = s.models().need(&s.jobs[at]) else { return Ok(s.view(&s.jobs[at])) };
        for w in s.wants.iter_mut().filter(|w| overlap(&need.items, &w.items)) {
            w.agreed.retain(|a| a != id);
            w.declined.push(id.to_string());
        }
        // Whisper was for a language TinyASR doesn't know. Go back, so the user sees that reason again
        if need.engine == Engine::Whisper && spoken(&s.jobs[at]).iter().any(|l| pack_for(l).is_none()) {
            s.jobs[at].model = Some(Engine::Tiny);
            self.jobs.save(&s.jobs[at])?;
        }
        s.drop_unused_wants();
        s.tell_needs();
        Ok(s.job(id).map_or(Json::Null, |j| s.view(j)))
    }

    /// These have their model now, so they go right after the current video
    fn to_next(&self, s: &mut Inside, ids: &[String]) {
        let (mut moved, rest): (Vec<Job>, Vec<Job>) = std::mem::take(&mut s.jobs).into_iter().partition(|j| ids.contains(&j.video.id));
        s.jobs = rest;
        let first = after_now(s, &s.jobs);
        for (at, job) in (first..).zip(&mut moved) {
            job.order = order_at(&s.jobs, at).unwrap_or(job.order);
            if let Err(e) = self.jobs.save(job) { self.note_unsaved(job, &e); }
            s.jobs.insert(at, job.clone());
        }
        for job in &moved { s.tell_job(job); }
    }

    /// Downloads what was asked for, one after another
    pub fn run_setup(&self) {
        loop {
            let mut s = self.lock();
            let items = loop {
                if s.closing { return; }
                if let Some(w) = s.wants.iter().find(|w| w.is_coming()) { break w.items.clone(); }
                s = self.wake.wait_timeout(s, Duration::from_secs(1)).unwrap_or_else(PoisonError::into_inner).0;
            };
            drop(s);
            self.download(&items);
        }
    }

    pub(super) fn download(&self, items: &[File]) {
        let same = |w: &Want| w.is_coming() && w.items.iter().map(|i| i.0).eq(items.iter().map(|i| i.0));
        let request = request_id().unwrap_or_default();
        let about = || obj([("got", setup::got_of(&self.files, items).into()), ("files", items.iter().map(|i| i.0).collect::<Vec<_>>().join(", ").into())]);
        self.log.write(Level::Info, "setup.started", &request, about());
        let _awake = StayAwake::start();
        let mut told = Instant::now();
        let done = setup::get(&self.files, items, &mut |_| {
            let s = self.lock();
            if told.elapsed() > Duration::from_millis(300) { told = Instant::now(); s.tell_setup(); s.tell_needs(); }
            s.wants.iter().any(same) && !s.closing
        });
        let mut s = self.lock();
        match done {
            Ok(()) => {
                self.log.write(Level::Info, "setup.finished", &request, about());
                let ours = s.wants.iter().position(same).map(|at| s.wants.remove(at));
                if let Some(engine) = ours.and_then(|w| w.switch) { let _ = self.choose(engine).inspect_err(|_| self.log.write(Level::Error, "setup.unsaved", &request, obj([]))); }
                let ids = waited_for(&s, items);
                self.to_next(&mut s, &ids);
                s.tell_jobs();
            }
            Err(Fail::Stopped) => self.log.write(Level::Info, "setup.stopped", &request, about()),
            Err(Fail::Because(why, detail)) => {
                if let Some(w) = s.wants.iter_mut().find(|w| same(w)) { w.failed = Some(why); }
                self.log.write(Level::Warn, why.event().unwrap_or("setup.failed"), &request, obj([("detail", detail.into())]));
            }
        }
        s.tell_setup();
        s.tell_needs();
        self.wake.notify_all();
    }
}

/// The videos that can start now that `items` are here. A redo that held the line isn't one of them, because it is already in its place
fn waited_for(s: &Inside, items: &[File]) -> Vec<String> {
    let models = s.models();
    let came = |j: &Job| used(&models, j).iter().any(|n| items.iter().any(|i| i.0 == *n));
    let held = |j: &Job| j.redo && j.model == Some(Engine::Whisper);
    s.jobs.iter().filter(|j| j.state == State::Waiting && !held(j) && models.need(j).is_none() && came(j)).map(|j| j.video.id.clone()).collect()
}

/// The model files chosen for a video whose languages are known. Empty for one that hasn't started
fn used(models: &Models, job: &Job) -> Vec<&'static str> {
    if job.model.is_none() && job.language.is_none() { return Vec::new(); }
    match job.model.unwrap_or(models.engine) {
        Engine::Whisper => vec![MODEL.0],
        Engine::Tiny => job.language.iter().chain(job.runs.iter().map(|r| &r.language)).filter_map(|l| pack_for(l)).map(|p| p.file.0).collect(),
    }
}
