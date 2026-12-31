//! Cleanup and thumbnails: removes old audio and logs, and fetches pictures for the listed videos.
use super::{Hub, Inside};
use crate::jobs::{Job, State};
use crate::youtube::thumb;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use parrot_core::json::obj;
use parrot_core::link;
use parrot_core::log::{request_id, Level};
use parrot_core::time;

/// How long to keep the audio of failed videos (ms)
const KEEP_SOUND: f64 = 7.0 * 86_400_000.0;
/// How long to keep logs (ms)
const KEEP_LOG: i64 = 14 * 86_400_000;

impl Hub {
    /// Runs at startup and once a day. Removes audio that failed over 7 days ago or has no job, logs older than 14 days, and unused thumbnails.
    pub fn tidy(&self) {
        // Hold the lock so no new job slips in while deleting
        let (mut s, found) = match self.library() { Ok(s) => (s, true), Err(_) => (self.lock(), false) };
        self.tidy_logs();
        // Without the library folder we can't tell which thumbnails are used, so leave them
        if found { self.tidy_thumbs(&mut s); }
        let now = time::now_millis() as f64;
        let old = |j: &Job| j.state == State::Failed && j.failed_at.is_none_or(|t| now - t > KEEP_SOUND);
        for id in self.jobs.sounds() {
            if s.doing(&id).is_some() || s.job(&id).is_some_and(|j| !old(j)) { continue; }
            match self.jobs.forget_sound(&id) {
                Ok(()) => self.log.write(Level::Info, "audio.removed", &request_id().unwrap_or_default(), obj([("videoId", id.as_str().into())])),
                Err(e) => self.log.write(Level::Error, "audio.kept", &request_id().unwrap_or_default(), obj([("detail", e.to_string().into())])),
            }
        }
    }

    /// Deletes files in `folder` that end in `ext` and whose name matches `old`. Callers match only names we create, so other files are left alone.
    fn sweep(&self, folder: &str, ext: &str, old: &dyn Fn(&str) -> bool) {
        for entry in std::fs::read_dir(self.files.data().join(folder)).into_iter().flatten().flatten() {
            if !entry.file_name().to_str().and_then(|n| n.strip_suffix(ext)).is_some_and(old) { continue; }
            if let Err(e) = self.files.remove_file(&entry.path()) {
                self.log.write(Level::Warn, "tidy.failed", &request_id().unwrap_or_default(), obj([("detail", e.to_string().into())]));
            }
        }
    }

    fn tidy_logs(&self) {
        // Log names are dates like `2026-12-28`, so they compare as text
        let oldest = time::iso_utc(time::now_millis() - KEEP_LOG);
        let is_date = |n: &str| n.len() == 10 && n.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
        self.sweep("logs", ".jsonl", &|n| is_date(n) && *n < oldest[..10]);
    }

    fn tidy_thumbs(&self, s: &mut Inside) {
        let used = |id: &str| s.library.find(id).is_some() || s.job(id).is_some() || s.checked.contains_key(id);
        self.sweep("thumbs", ".jpg", &|id| link::is_video_id(id) && !used(id));
    }

    /// While the app is open, fetches missing thumbnails for the listed videos. Failed ones are tried again after 10 minutes.
    pub fn keep_thumbs(&self) {
        // Videos already tried, with the time if it failed
        let mut tried: HashMap<String, Option<Instant>> = HashMap::new();
        const AGAIN: Duration = Duration::from_secs(600);
        let mut missed = 0;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let ids: Vec<String> = {
                let s = self.lock();
                if !s.people.values().any(|p| p.app) { continue; }
                s.checked.keys().chain(s.jobs.iter().map(|j| &j.video.id)).chain(s.library.list().iter().filter_map(|e| e.script.id.as_ref()))
                    .filter(|id| tried.get(*id).is_none_or(|failed| failed.is_some_and(|t| t.elapsed() > AGAIN))).cloned().collect()
            };
            // Fetch in batches so the UI redraws only now and then
            let (mut got, mut asked, folder) = (0, 0, self.files.data().join("thumbs"));
            for id in ids {
                // Skip existing pictures freely, but download at most eight at a time
                if folder.join(format!("{id}.jpg")).is_file() { tried.insert(id, None); continue; }
                if asked == 8 { break; }
                asked += 1;
                let done = thumb(&self.files, &id);
                match done { Ok(true) => { got += 1; missed = 0; } Ok(false) => {} Err(_) => missed += 1 }
                tried.insert(id, done.is_err().then(Instant::now));
            }
            if got > 0 { self.lock().tell_library(); }
            // Rest for a while if we are offline or many videos have no picture
            if missed >= 5 { missed = 0; std::thread::sleep(Duration::from_secs(60)); }
        }
    }
}
