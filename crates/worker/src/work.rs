//! Transcribes one video from start to finish. If stopped and called again, continues from where it left off.
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use crate::jobs::{Engine, Job, Jobs, Part, State};
use crate::listen::{self, News, Order};
use crate::spoken::{main_language, Run};
use crate::text::Para;
use crate::tool::{patience, Tool};
use crate::youtube::convert;
use crate::{script, setup, text};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::log::{Level, Log};
use parrot_core::model::VAD;
use parrot_core::time;

/// Free disk space needed before downloading
const NEED_SPACE: u64 = 2_000_000_000;

pub struct Work<'a> {
    pub files: &'a Files,
    pub log: &'a Log,
    pub jobs: &'a Jobs,
    pub tool: &'a Tool,
    pub stop: &'a Stop,
    /// Path of this video's transcript in the given folder, if any
    pub old: &'a dyn Fn(&str, &Path) -> Option<PathBuf>,
    /// Whether this is a redo. Asked at save time because the request can change midway
    pub redo: &'a dyn Fn() -> bool,
    /// Called once it is known which language is spoken where
    pub planned: &'a dyn Fn(&[Run]),
    /// Whether the models for those languages are there
    pub ready: &'a dyn Fn() -> bool,
    /// Called when it ends without replacing the existing transcript
    pub kept: &'a dyn Fn(),
    /// Called when a wait after a YouTube refusal begins (`true`) and ends (`false`)
    pub retrying: &'a dyn Fn(bool),
    /// Held while saving so the library folder can't change
    pub saving: &'a Mutex<()>,
}

/// How much of the loading progress is the download. The rest is finding the languages, which the user sees as part of loading
const DOWNLOAD: f64 = 0.4;

/// How far it is: a ratio (0 to 1) while loading, seconds into the video while transcribing
pub type Progress<'a> = dyn FnMut(State, f64) + 'a;

impl Work<'_> {
    fn note(&self, job: &Job, kind: &str, record: Json) { self.log.write(Level::Info, kind, &job.request, record); }

    pub fn run(&self, job: &Job, progress: &mut Progress) -> Result<PathBuf, Fail> {
        if self.files.free_space(self.files.data())? < NEED_SPACE { return fail(Why::NoSpace, "less than 2 GB free"); }
        let share = if job.language.is_some() || !job.runs.is_empty() { 1.0 } else { DOWNLOAD };
        let wav = self.sound(job, &mut |state, p| progress(state, p * share))?;
        let runs = self.runs(job, &wav, progress)?;
        // The user has to agree to the download first. Meanwhile the next video goes on
        if !(self.ready)() { return Err(Fail::Stopped); }
        let parts = self.listen(job, &wav, &runs, progress)?;
        let segments: Vec<_> = parts.into_iter().flat_map(|p| p.segments).collect();
        if segments.iter().all(|s| s.text.is_empty()) { return fail(Why::Empty, "no text came out"); }
        let paras = text::paragraphs(&segments, job.video.seconds);
        self.stop.check()?;
        self.save(job, main_language(&runs).unwrap_or_default(), &paras)
    }

    /// Saves to the library and returns the path. If the existing transcript is kept, that one's path
    fn save(&self, job: &Job, language: &str, paras: &[Para]) -> Result<PathBuf, Fail> {
        let id = &job.video.id;
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = self.files.library();
        // It may have started while the folder was missing, and the video turns out to be there already. Unless this is a redo, leave that text alone
        let redo = (self.redo)();
        let old = (self.old)(id, &folder);
        if let Some(old) = old.as_ref().filter(|_| !redo) { (self.kept)(); return Ok(old.clone()); }
        // Keep the title if the user changed it meanwhile
        let mut video = job.video.clone();
        if let Some((head, _)) = old.as_ref().and_then(|p| script::read_head(p).ok()) { video.title = head.title; }
        let text = script::render(&video, language, &time::local_date(time::now_millis()), paras);
        let path = match script::save(self.files, &folder, &video, &text, old.as_deref()) {
            // If the library folder is missing or not writable, set the transcript aside and move it when the folder is back
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::NotADirectory) => {
                self.log.write(Level::Warn, "library.missing", &job.request, obj([("detail", e.to_string().into())]));
                let aside = self.files.create_dir(&self.files.data().join("unsaved"))?;
                // If the returning folder has an older transcript, only a redo replaces it
                let mark = redo_mark(&aside, id);
                if redo { self.files.write(&mark, b"")?; } else if mark.is_file() { self.files.remove_file(&mark)?; }
                script::save(self.files, &aside, &video, &text, (self.old)(id, &aside).as_deref())?
            }
            path => path?,
        };
        let chars: usize = paras.iter().map(|p| p.text.chars().count()).sum();
        self.note(job, "script.saved", obj([("videoId", id.as_str().into()), ("paragraphs", paras.len().into()), ("chars", chars.into())]));
        Ok(path)
    }

    fn sound(&self, job: &Job, progress: &mut Progress) -> Result<PathBuf, Fail> {
        let id = &job.video.id;
        let wav = self.files.data().join("audio").join(format!("{id}.wav"));
        if wav.is_file() { return Ok(wav); }
        let begin = Instant::now();
        progress(State::Downloading, 0.0);
        self.note(job, "download.started", obj([("videoId", id.as_str().into())]));
        let m4a = self.fetch(job, progress)?;
        self.note(job, "download.finished", obj([("bytes", std::fs::metadata(&m4a)?.len().into()), ("durationMs", (begin.elapsed().as_millis() as u64).into())]));
        let wav = convert(self.files, &m4a, self.stop)?;
        self.note(job, "audio.converted", obj([("bytes", std::fs::metadata(&wav)?.len().into())]));
        // Transcription only needs the converted audio
        self.files.remove_file(&m4a)?;
        Ok(wav)
    }

    /// If YouTube refuses or the internet drops, waits and tries the same thing again. The download resumes where it stopped.
    fn fetch(&self, job: &Job, progress: &mut Progress) -> Result<PathBuf, Fail> {
        again(&mut |why, wait| {
            let blocked = why == Why::Blocked;
            if blocked { (self.retrying)(true); }
            self.stop.sleep(patience(wait))?;
            if blocked { (self.retrying)(false); }
            self.note(job, "job.retried", obj([("videoId", job.video.id.as_str().into()), ("reason", why.key().into()), ("afterSeconds", wait.into())]));
            Ok(())
        }, &mut || {
            let done = self.tool.run(&job.request, self.stop, &mut |yt| yt.sound(&job.video.id, self.stop, &mut |p| progress(State::Downloading, p)));
            if let Err(Fail::Because(why @ (Why::Offline | Why::Blocked), detail)) = &done {
                self.log.write(Level::Warn, why.event().unwrap_or("network.failed"), &job.request, obj([("videoId", job.video.id.as_str().into()), ("detail", detail.as_str().into())]));
            }
            done
        })
    }

    /// This run can go on even if the probabilities can't be saved
    fn keep_probs(&self, job: &Job, wav: &Path, probs: &[f32]) {
        let path = listen::probs_path(wav, &self.files.data().join(VAD.0));
        if let Err(e) = self.files.write(&path, &listen::probs_bytes(probs)) { self.log.write(Level::Warn, "probs.unsaved", &job.request, obj([("detail", e.to_string().into())])); }
    }

    /// Which language is spoken where: what was found before, what the user chose, or what we hear
    fn runs(&self, job: &Job, wav: &Path, progress: &mut Progress) -> Result<Vec<Run>, Fail> {
        if let Some(language) = &job.language { return Ok(vec![Run { start: 0.0, end: f64::MAX, language: language.clone() }]); }
        if !job.runs.is_empty() { return Ok(job.runs.clone()); }
        // If an AI asked for this video meanwhile, even the small language model needs a yes first
        if !(self.ready)() { return Err(Fail::Stopped); }
        setup::get_lid(self.files, &mut |_| self.stop.check().is_ok())?;
        let mut found = Vec::new();
        listen::find_runs(self.files, wav, self.stop, &mut |news| {
            match news { News::Probs(p) => self.keep_probs(job, wav, &p), News::Checked(p) => progress(State::Downloading, DOWNLOAD + (1.0 - DOWNLOAD) * p), News::Runs(r) => found = r, _ => {} }
            Ok(true)
        })?;
        if found.is_empty() { return fail(Why::Empty, "no language we know"); }
        let list = found.iter().map(|r| format!("{} {:.1}", r.language, r.start)).collect::<Vec<_>>().join(", ");
        self.note(job, "language.detected", obj([("runs", list.into())]));
        (self.planned)(&found);
        Ok(found)
    }

    fn listen(&self, job: &Job, wav: &Path, runs: &[Run], progress: &mut Progress) -> Result<Vec<Part>, Fail> {
        let mut parts = self.jobs.parts(&job.video.id)?;
        let mut crashed_at = None;
        loop {
            progress(State::Transcribing, parts.last().map_or(0.0, |p| p.end));
            let begin = Instant::now();
            let kept = parts.len();
            let before = parts.clone();
            let order = Order { engine: job.model.unwrap_or(Engine::Whisper), runs, parts: &before };
            let done = listen::run(self.files, wav, &order, self.stop, &mut |news| match news {
                News::Probs(p) => { self.keep_probs(job, wav, &p); Ok(true) }
                News::Speech { seconds, spans } => {
                    self.note(job, "speech.detected", obj([("seconds", seconds.into()), ("parts", spans.len().into()), ("kept", kept.into())]));
                    // Don't append to chunks that an earlier version split differently
                    let fits = parts.len() <= spans.len() && parts.iter().zip(&spans).all(|(p, s)| (p.start, p.end) == *s);
                    if !fits { self.jobs.forget_parts(&job.video.id)?; parts.clear(); }
                    Ok(fits)
                }
                News::Checked(_) => Ok(true),
                News::Runs(_) => fail(Why::Crashed, "languages out of order"),
                News::Part(index, part) => {
                    if index != parts.len() { return fail(Why::Crashed, "chunks out of order"); }
                    self.jobs.add_part(&job.video.id, index, &part)?;
                    let chars: usize = part.segments.iter().map(|s| s.text.chars().count()).sum();
                    self.note(job, "part.finished", obj([("index", index.into()), ("start", part.start.into()), ("end", part.end.into()), ("chars", chars.into()), ("elapsedMs", (begin.elapsed().as_millis() as u64).into())]));
                    progress(State::Transcribing, part.end);
                    parts.push(part);
                    Ok(true)
                }
            });
            match done {
                Ok(true) => return Ok(parts),
                Ok(false) => {}
                // After a crash, redo from that chunk. Give up when the same chunk crashes twice
                Err(Fail::Because(Why::Crashed, detail)) => {
                    self.log.write(Level::Warn, "transcribe.crashed", &job.request, obj([("part", parts.len().into()), ("detail", detail.as_str().into())]));
                    if crashed_at.replace(parts.len()) == Some(parts.len()) { return fail(Why::Crashed, detail); }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// Marks a set-aside transcript as a redo
pub fn redo_mark(aside: &Path, id: &str) -> PathBuf { aside.join(format!("{id}.redo")) }

/// Offline: waits 10, 30 and 90 seconds for three more tries. Refused by YouTube: waits 10 and 30 seconds, three tries in all. Other failures return at once.
fn again<T>(rest: &mut dyn FnMut(Why, u64) -> Result<(), Fail>, once: &mut dyn FnMut() -> Result<T, Fail>) -> Result<T, Fail> {
    let (mut offline, mut blocked) = ([10, 30, 90].into_iter(), [10, 30].into_iter());
    loop {
        let (why, detail) = match once() { Err(Fail::Because(why, detail)) => (why, detail), done => return done };
        let wait = match why { Why::Offline => offline.next(), Why::Blocked => blocked.next(), _ => None };
        match wait { Some(wait) => rest(why, wait)?, None => return fail(why, detail) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_and_blocked_are_tried_again_after_longer_rests() {
        // The waits and the number of tries when it works on try `works_at`
        let go = |works_at: usize, why: Why| {
            let (mut rests, mut tries) = (vec![], 0);
            let done = again(&mut |_, w| { rests.push(w); Ok(()) }, &mut || { tries += 1; if tries == works_at { Ok(()) } else { fail(why, "") } });
            (done.is_ok(), rests, tries)
        };
        assert_eq!(go(0, Why::Offline), (false, vec![10, 30, 90], 4));
        assert_eq!(go(3, Why::Offline), (true, vec![10, 30], 3));
        assert_eq!(go(0, Why::Blocked), (false, vec![10, 30], 3));
        assert_eq!(go(2, Why::Blocked), (true, vec![10], 2));
        assert_eq!(go(0, Why::Login), (false, vec![], 1), "로그인이 필요한 영상은 다시 하지 않는다");
        let mut tries = 0;
        assert!(matches!(again::<()>(&mut |_, _| Err(Fail::Stopped), &mut || { tries += 1; fail(Why::Blocked, "") }), Err(Fail::Stopped)));
        assert_eq!(tries, 1, "쉬다가 멈추면 다시 하지 않는다");
    }
}
