//! Transcribes one video at a time: takes the next one from the queue, sends events while it runs and handles the end.
use super::shelf::{newest_in, with_place};
use super::{Hub, Inside, Now, StayAwake};
use crate::child::Stop;
use crate::fail::{Fail, Why};
use crate::jobs::{Engine, From, Job, State};
use crate::library::Entry;
use crate::spoken::Run;
use crate::work::Work;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};
use parrot_core::json::obj;
use parrot_core::log::Level;
use parrot_core::time;

impl Hub {
    /// Waits for the next job. `None` when it is time to quit
    pub(super) fn next(&self) -> Option<(Job, Arc<Stop>)> {
        let mut s = self.lock();
        loop {
            if s.closing { return None; }
            let app = s.people.values().any(|p| p.app);
            let models = s.models();
            // Skip videos that need a model. Each one that holds the line ends the search
            let ready = s.jobs.iter().position(|j| j.state == State::Waiting && (app || j.from == From::Ai) && models.need(j).is_none_or(|n| s.holds_the_line(j, &n)))
                .filter(|&at| models.any() && models.need(&s.jobs[at]).is_none());
            if let Some(at) = ready {
                if s.jobs[at].model.is_none() {
                    // From here on this video keeps its model. Chunks without one are from before there was a choice
                    let old = self.jobs.parts(&s.jobs[at].video.id).is_ok_and(|p| !p.is_empty());
                    s.jobs[at].model = Some(if old { Engine::Whisper } else { models.engine });
                    if let Err(e) = self.jobs.save(&s.jobs[at]) { self.note_unsaved(&s.jobs[at], &e); }
                }
                let job = self.to_front(&mut s, at);
                let stop = Arc::new(Stop::default());
                s.now = Some(Now {
                    id: job.video.id.clone(),
                    stop: stop.clone(),
                    progress: 0.0,
                    begin: Instant::now(),
                    first: None,
                    again: false,
                    kept: false,
                    retrying: false,
                });
                return Some((job, stop));
            }
            s = self.wake.wait_timeout(s, Duration::from_secs(1)).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Moves the starting video to the top, so the current one shows first even when the app is away and its videos are skipped for the AI's.
    fn to_front(&self, s: &mut Inside, at: usize) -> Job {
        if at > 0 {
            let mut job = s.jobs.remove(at);
            job.order = s.jobs[0].order - 1.0;
            // Transcribe even if this can't be saved. Only the order would revert after a restart
            if let Err(e) = self.jobs.save(&job) { self.note_unsaved(&job, &e); }
            s.jobs.insert(0, job);
        }
        s.jobs[0].clone()
    }

    pub fn run_jobs(&self) { while let Some((job, stop)) = self.next() { self.run_job(&job, &stop); } }

    pub(super) fn run_job(&self, job: &Job, stop: &Stop) {
        let id = job.video.id.as_str();
        let _awake = StayAwake::start();
        let work = Work {
            files: &self.files,
            log: &self.log,
            jobs: &self.jobs,
            tool: &self.tool,
            stop,
            old: &|id, folder| newest_in(&self.library_or_last(), folder, id),
            redo: &|| self.wants_redo(job),
            planned: &|runs| self.planned(id, runs),
            ready: &|| { let s = self.lock(); s.job(id).is_none_or(|j| s.models().need(j).is_none()) },
            kept: &|| self.kept(id),
            retrying: &|on| self.retrying(id, on),
            saving: &self.saving,
        };
        let done = work.run(job, &mut |state, progress| self.progress(id, state, progress));
        self.finish(job, done);
    }

    /// Whether this is a redo. It may have been asked for after the start, so look at the queue as it is now
    pub(super) fn wants_redo(&self, job: &Job) -> bool { self.lock().job(&job.video.id).map_or(job.redo, |j| j.redo) }

    /// Keep the languages found, so it doesn't have to be done again after a stop
    fn planned(&self, id: &str, runs: &[Run]) {
        let mut s = self.lock();
        // The language may just have been changed by the user
        if s.now.as_ref().is_some_and(|n| n.stop.is_stopped()) { return; }
        let Some(job) = s.jobs.iter_mut().find(|j| j.video.id == id) else { return };
        job.runs = runs.to_vec();
        if let Err(e) = self.jobs.save(job) { self.note_unsaved(job, &e); }
    }

    pub(super) fn kept(&self, id: &str) { if let Some(n) = self.lock().doing_mut(id) { n.kept = true; } }

    /// YouTube refused and the wait began (`true`), or the wait is over and the download starts again (`false`)
    pub(super) fn retrying(&self, id: &str, on: bool) {
        let mut s = self.lock();
        let Some(now) = s.doing_mut(id).filter(|n| !n.stop.is_stopped()) else { return };
        now.retrying = on;
        if let Some(job) = s.job(id) { s.tell_job(job); }
    }

    pub(super) fn progress(&self, id: &str, state: State, progress: f64) {
        let mut s = self.lock();
        let closing = s.closing;
        // Ignore events that arrive after a stop. The same video may already be back in the queue through undo
        if s.now.as_ref().is_some_and(|n| n.stop.is_stopped()) { return; }
        if let Some(now) = &mut s.now {
            // When a newer version takes over, stop after saving the chunk that just finished
            if closing { now.stop.stop(); }
            now.progress = progress;
            if state == State::Transcribing && now.first.is_none() {
                now.first = Some(progress);
                now.begin = Instant::now();
            }
        }
        let Some(job) = s.jobs.iter_mut().find(|j| j.video.id == id) else { return };
        if job.state != state {
            job.state = state;
            if let Err(e) = self.jobs.save(job) { self.note_unsaved(job, &e); }
        }
        if let Some(job) = s.job(id) { s.tell_job(job); }
    }

    pub(super) fn finish(&self, job: &Job, done: Result<PathBuf, Fail>) {
        let id = job.video.id.as_str();
        let mut s = self.lock();
        let (again, kept) = s.now.take().map_or((false, false), |n| (n.again, n.kept));
        self.wake.notify_all();
        let Some(at) = s.place_of(id) else {
            // Clean up what was written between the stop request and the actual stop
            if let Err(e) = self.jobs.remove(id) { self.note_unsaved(job, &e); }
            return;
        };
        // A redo was asked for just as we finished by keeping the old text. Run again from the saved chunks so the new text replaces it
        if again || (kept && s.jobs[at].redo) {
            // Also drop chunks that finished while the language was changing
            if again { let _ = self.jobs.forget_parts(id); }
            s.jobs[at].state = State::Waiting;
            let _ = self.jobs.save(&s.jobs[at]);
            s.tell_job(&s.jobs[at]);
            return;
        }
        match done {
            Ok(path) => self.finished(&mut s, at, &path),
            // Also when it turned out to need a model
            Err(Fail::Stopped) => { s.jobs[at].state = State::Waiting; let _ = self.jobs.save(&s.jobs[at]); s.tell_jobs(); }
            Err(Fail::Because(why, detail)) => self.failed(&mut s, at, why, detail),
        }
    }

    /// Done: takes it off the queue and announces the new transcript
    fn finished(&self, s: &mut Inside, at: usize, path: &Path) {
        let job = s.jobs.remove(at);
        let v = &job.video;
        if let Err(e) = self.jobs.remove(&v.id) { self.note_unsaved(&job, &e); }
        let _ = self.refresh(s);
        self.log.write(Level::Info, "job.finished", &job.request, obj([("videoId", v.id.as_str().into())]));
        s.tell_library();
        // Name the video even if the file was deleted right after saving. With an empty event, the UI and commands waiting for it wouldn't know it ended
        let made = match Entry::open(path).ok().or_else(|| s.library.find(&v.id)) {
            Some(entry) => with_place(&entry, &self.files),
            None => obj([("videoId", v.id.as_str().into()), ("title", v.title.as_str().into()), ("channel", v.channel.as_str().into()),
                ("seconds", v.seconds.into()), ("path", path.to_string_lossy().into_owned().into())]),
        };
        s.tell("job.done", made);
    }

    /// Failed: stays in the queue with the reason
    fn failed(&self, s: &mut Inside, at: usize, why: Why, detail: String) {
        let job = &mut s.jobs[at];
        job.state = State::Failed;
        job.error = Some(why);
        job.failed_at = Some(time::now_millis() as f64);
        let _ = self.jobs.save(job);
        let id = job.video.id.as_str();
        // A video without speech will fail the same way again, so don't keep its audio
        if why == Why::Empty { let _ = self.jobs.forget_sound(id); let _ = self.jobs.forget_parts(id); }
        // These failures were already logged while retrying
        let noted = matches!(why, Why::Offline | Why::Blocked | Why::Unreadable | Why::Crashed);
        if let Some(kind) = why.event().filter(|_| !noted) { self.log.write(Level::Warn, kind, &job.request, obj([("videoId", id.into())])); }
        self.log.write(Level::Error, "job.failed", &job.request, obj([("videoId", id.into()), ("code", why.code().into()), ("reason", why.key().into()), ("detail", detail.into())]));
        s.tell("job.failed", s.view(&s.jobs[at]));
    }
}
