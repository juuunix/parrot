//! The queue: checks links, adds videos, reorders them and removes them.
use super::shelf::done;
use super::{Hub, Inside};
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use crate::jobs::{Engine, From, Job, State};
use crate::text::{self, Para};
use crate::youtube::Video;
use parrot_core::json::{obj, Json};
use parrot_core::link::{self, video_id};
use parrot_core::log::{request_id, Level};

impl Hub {
    pub(super) fn check(&self, url: &str, stop: &Stop) -> Result<Json, Fail> {
        let request = request_id()?;
        let id = video_id(url).or_else(|e| {
            let why = match e { link::BadLink::NotYoutube => Why::NotYoutube, link::BadLink::Playlist => Why::Playlist };
            self.log.write(Level::Info, "video.rejected", &request, obj([("reason", why.key().into())]));
            fail(why, "")
        })?;
        {
            let (s, found) = self.script_of(&id);
            if let Some(entry) = found { return Ok(done(&entry, &self.files)); }
            if let Some(job) = s.job(&id).filter(|j| j.video.is_known()) { return Ok(obj([("state", "queued".into()), ("lost", s.lost.into()), ("video", s.view(job))])); }
        }
        // Report missing setup first; the download tool may not be there yet either
        if !self.lock().has_model() { return fail(Why::NoModel, ""); }
        let video = self.info(&id, &request, stop)?;
        let about = obj([("videoId", id.as_str().into()), ("title", video.title.as_str().into()), ("channel", video.channel.as_str().into()), ("seconds", video.seconds.into())]);
        let mut s = self.lock();
        s.checked.insert(id, video);
        Ok(obj([("state", "new".into()), ("lost", s.lost.into()), ("video", about)]))
    }

    /// Asks YouTube about a video. Someone is waiting for the answer, so if we are offline or YouTube refuses, say so at once instead of retrying.
    fn info(&self, id: &str, request: &str, stop: &Stop) -> Result<Video, Fail> {
        let done = self.tool.run(request, stop, &mut |yt| yt.info(id, stop));
        match &done {
            Ok(v) => self.log.write(Level::Info, "video.checked", request, obj([("videoId", id.into()), ("seconds", v.seconds.into())])),
            Err(Fail::Stopped) => {}
            Err(Fail::Because(why, detail)) => self.log.write(Level::Warn, why.event().unwrap_or("video.rejected"), request,
                obj([("videoId", id.into()), ("reason", why.key().into()), ("detail", detail.as_str().into())])),
        }
        done
    }

    /// Puts a failed video back at the end of the queue.
    pub(super) fn retry(&self, id: &str, stop: &Stop) -> Result<Json, Fail> {
        if self.lock().job(id).is_none() { return fail(Why::NotWaiting, "not in the queue"); }
        self.add(id, From::App, None, stop)
    }

    pub(super) fn add(&self, id: &str, from: From, language: Option<&str>, stop: &Stop) -> Result<Json, Fail> { self.enqueue(id, from, language, None, false, stop) }

    /// The text transcribed so far
    pub(super) fn read_parts(&self, id: &str) -> Result<Json, Fail> {
        if self.lock().job(id).is_none() { return fail(Why::NotWaiting, "not in the queue"); }
        let segments: Vec<_> = self.jobs.parts(id)?.into_iter().flat_map(|p| p.segments).collect();
        // The audio isn't finished yet, so don't add the closing "no speech" mark
        let paras = text::paragraphs(&segments, 0.0);
        Ok(obj([("paragraphs", paras.iter().map(Para::to_json).collect::<Vec<_>>().into())]))
    }

    /// Transcribes an existing transcript again. The old one stays until the new one is done.
    pub(super) fn redo(&self, id: &str, from: From, language: Option<&str>, model: Option<Engine>, stop: &Stop) -> Result<Json, Fail> {
        if language.is_some_and(|l| !parrot_core::lang::is_known(l)) { return fail(Why::BadRequest, "unknown language"); }
        let mut s = self.shelf()?;
        let Some(entry) = s.library.find(id) else { return fail(Why::NotFound, "not in the library") };
        let t = &entry.script;
        // If the transcript's own details are complete, don't ask YouTube again. This also keeps a title the user edited
        if t.seconds > 0.0 {
            let video = Video { id: id.to_string(), title: t.title.clone(), channel: t.channel.clone(), seconds: t.seconds, uploaded: t.uploaded.clone() };
            s.checked.insert(id.to_string(), video);
        }
        if let Some(at) = s.place_of(id) {
            let (other, engine) = (s.jobs[at].language.as_deref() != language, model.is_some() && s.jobs[at].model != model);
            if s.jobs[at].state == State::Failed {
                // Chunks left by the failed run are useless in another language or model
                if other || engine { self.jobs.forget_parts(id)?; s.jobs[at].language = language.map(str::to_string); s.jobs[at].model = model; }
                s.jobs[at].redo = true;
            } else if other && language.is_some() || engine {
                // Picking another language or model during a redo starts over with it
                // Drop the chunks first, so that quitting right here can't continue the old language's text
                self.jobs.forget_parts(id)?;
                if language.is_some() { s.jobs[at].language = language.map(str::to_string); }
                if engine { s.jobs[at].model = model; }
                self.jobs.save(&s.jobs[at])?;
                if let Some(n) = s.doing_mut(id) { n.again = true; n.stop.stop(); }
            }
        }
        drop(s);
        let job = self.enqueue(id, from, language, model, true, stop)?;
        // The user saw that this model still has to be downloaded and went on
        if from == From::App && model.is_some() { return Ok(obj([("state", "queued".into()), ("video", self.allow(id, from)?)])); }
        Ok(job)
    }

    pub(super) fn enqueue(&self, id: &str, from: From, language: Option<&str>, model: Option<Engine>, redo: bool, stop: &Stop) -> Result<Json, Fail> {
        if !self.lock().has_model() { return fail(Why::NoModel, ""); }
        if language.is_some_and(|l| !parrot_core::lang::is_known(l)) { return fail(Why::BadRequest, "unknown language"); }
        let known = {
            let (s, found) = self.script_of(id);
            let old = s.job(id);
            // It may have finished between the check and this request. Transcribing it again is a separate request
            if let Some(entry) = found.filter(|_| old.is_none() && !redo) { return Ok(done(&entry, &self.files)); }
            old.is_some_and(|j| j.video.is_known()) || s.checked.contains_key(id)
        };
        // Do the slow part outside the lock
        let fetched = if known { None } else { Some(self.info(id, &request_id()?, stop)?) };

        let mut s = self.lock();
        let old = s.place_of(id);
        let last = next_order(&s.jobs);
        // If another request looked it up first, use that result
        let fresh = s.checked.get(id).cloned().or(fetched);
        let gone = || fail(Why::NotFound, "gone in the meantime");
        let mut job = match old {
            // Same as a retry for a failed job
            Some(at) if s.jobs[at].state == State::Failed => {
                let before = s.jobs[at].clone();
                self.log.write(Level::Info, "job.retried", &before.request, obj([("videoId", id.into())]));
                let video = if before.video.is_known() { before.video } else { fresh.map_or_else(gone, Ok)? };
                Job { video, state: State::Waiting, error: None, failed_at: None, order: last, ..before }
            }
            Some(at) => s.jobs[at].clone(),
            None => Job {
                video: fresh.map_or_else(gone, Ok)?,
                state: State::Waiting,
                order: last,
                from,
                language: language.map(str::to_string),
                model,
                runs: Vec::new(),
                redo,
                error: None,
                failed_at: None,
                request: request_id()?,
            },
        };
        // If a redo is asked for while waiting or running, the new text replaces the old one when done
        job.redo |= redo;
        // Keep its place if it is running or already in the AI's turn
        let stays = s.doing(id).is_some() || old.is_some_and(|at| s.jobs[at].from == From::Ai && s.jobs[at].state != State::Failed);
        if from == From::Ai {
            job.from = From::Ai;
            if !stays { job.order = ai_order(&s, id); }
        }
        // Save to disk before it joins the queue
        self.jobs.save(&job)?;
        match old {
            Some(at) => s.jobs[at] = job.clone(),
            None => {
                self.log.write(Level::Info, "job.added", &job.request, obj([("videoId", id.into()), ("from", from.name().into()), ("seconds", job.video.seconds.into())]));
                s.jobs.push(job.clone());
            }
        }
        s.checked.remove(id);
        s.jobs.sort_by(|a, b| a.order.total_cmp(&b.order));
        s.tell_job(&job);
        self.wake.notify_all();
        Ok(obj([("state", "queued".into()), ("video", s.view(&job))]))
    }

    /// Moves a waiting video in front of `before`, or to the end without `before`. Never ahead of the video being processed.
    pub(super) fn move_to(&self, id: &str, before: Option<&str>) -> Result<Json, Fail> {
        let mut s = self.lock();
        let Some(from) = s.place_of(id).filter(|&at| s.jobs[at].state == State::Waiting && s.doing(id).is_none()) else { return fail(Why::NotWaiting, "not a waiting video") };
        if before == Some(id) { return Ok(s.line()); }
        let mut line = s.jobs.clone();
        let job = line.remove(from);
        let wanted = match before {
            Some(b) => line.iter().position(|j| j.video.id == b).map_or_else(|| fail(Why::NotWaiting, "no such video to go before"), Ok)?,
            None => line.len(),
        };
        let at = wanted.max(after_now(&s, &line));
        let order = order_at(&line, at).unwrap_or(job.order);
        line.insert(at, Job { order, ..job });
        // Renumber everything when there is no room left between two order numbers
        if line.windows(2).any(|w| w[1].order - w[0].order < 1e-6) { for (n, j) in line.iter_mut().enumerate() { j.order = n as f64 + 1.0; } }
        for j in &line { if s.job(&j.video.id).is_none_or(|old| old.order != j.order) { self.jobs.save(j)?; } }
        s.jobs = line;
        self.log.write(Level::Info, "job.moved", &s.jobs[at].request, obj([("videoId", id.into()), ("at", at.into())]));
        for j in &s.jobs { s.tell_job(j); }
        Ok(s.line())
    }

    /// Stops a video and removes it from the queue, with its audio and chunks.
    pub(super) fn drop_job(&self, id: &str) -> Result<Json, Fail> {
        let mut s = self.lock();
        let Some(at) = s.place_of(id) else { return fail(Why::NotWaiting, "not in the queue") };
        if let Some(n) = s.doing(id) { n.stop.stop(); }
        self.jobs.remove(id)?;
        let job = s.jobs.remove(at);
        s.drop_unused_wants();
        self.log.write(Level::Info, "job.stopped", &job.request, obj([("videoId", id.into()), ("was", job.state.name().into())]));
        let Json::Obj(mut view) = s.view(&job) else { return Ok(Json::Null) };
        view.retain(|(k, _)| k != "state" && k != "failure" && k != "need");
        view.push(("state".into(), "stopped".into()));
        view.push(("failure".into(), Why::Dropped.to_json()));
        s.tell("job.changed", Json::Obj(view));
        // So that undoing this doesn't have to ask YouTube again
        if job.video.is_known() { s.checked.insert(id.to_string(), job.video); }
        Ok(Json::Null)
    }
}

pub(super) fn next_order(jobs: &[Job]) -> f64 { jobs.iter().map(|j| j.order).fold(0.0, f64::max) + 1.0 }

/// The place right after the current video. The front if there is none or it isn't in `line`
pub(super) fn after_now(s: &Inside, line: &[Job]) -> usize {
    line.iter().position(|j| s.doing(&j.video.id).is_some()).map_or(0, |at| at + 1)
}

/// The order number for inserting at `at` in `line`. `None` if `line` is empty
pub(super) fn order_at(line: &[Job], at: usize) -> Option<f64> {
    match (at.checked_sub(1).map(|i| line[i].order), line.get(at).map(|j| j.order)) {
        (Some(left), Some(right)) => Some((left + right) / 2.0),
        (Some(left), None) => Some(left + 1.0),
        (None, Some(right)) => Some(right - 1.0),
        (None, None) => None,
    }
}

/// The place for a video newly requested by the AI: after the current video and the AI's videos directly behind it.
/// AI videos the user moved further back don't count.
fn ai_order(s: &Inside, id: &str) -> f64 {
    let line: Vec<Job> = s.jobs.iter().filter(|j| j.video.id != id && j.state != State::Failed).cloned().collect();
    let next = after_now(s, &line);
    let at = next + line[next..].iter().take_while(|j| j.from == From::Ai).count();
    order_at(&line, at).unwrap_or(1.0)
}
