//! Files that record the queued jobs and the transcribed chunks.
use crate::fail::Why;
use crate::spoken::Run;
use crate::whisper::Heard;
use crate::youtube::Video;
use std::io::{self, Write};
use std::path::PathBuf;
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::link::is_video_id;
use parrot_core::model::{MODEL_NAME, TINY_NAME};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Waiting, Downloading, Transcribing, Failed }

impl State {
    pub fn name(self) -> &'static str { match self { State::Waiting => "waiting", State::Downloading => "downloading", State::Transcribing => "transcribing", State::Failed => "failed" } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From { App, Ai }

impl From { pub fn name(self) -> &'static str { match self { From::App => "app", From::Ai => "ai" } } }

/// A model the user can choose
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine { Tiny, Whisper }

impl Engine {
    pub fn name(self) -> &'static str { match self { Engine::Tiny => TINY_NAME, Engine::Whisper => MODEL_NAME } }
    pub fn from_name(name: &str) -> Option<Engine> { [Engine::Tiny, Engine::Whisper].into_iter().find(|e| e.name() == name) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub video: Video,
    pub state: State,
    pub order: f64,
    pub from: From,
    /// The language the user chose. Detected if `None`
    pub language: Option<String>,
    /// The model it is transcribed with, set when it starts. It stays the same to the end, whatever the settings become
    pub model: Option<Engine>,
    /// Which language is spoken where. Empty until that is known
    pub runs: Vec<Run>,
    /// Whether this redoes an existing transcript. The old one is replaced once this is done
    pub redo: bool,
    pub error: Option<Why>,
    /// When it failed (ms since 1970)
    pub failed_at: Option<f64>,
    /// Ties log lines together. Made when the job is queued
    pub request: String,
}

impl Job {
    pub fn to_json(&self) -> Json {
        let v = &self.video;
        obj([("videoId", v.id.as_str().into()), ("title", v.title.as_str().into()), ("channel", v.channel.as_str().into()), ("duration", v.seconds.into()),
            ("uploadDate", v.uploaded.as_str().into()), ("state", self.state.name().into()), ("order", self.order.into()), ("from", self.from.name().into()),
            ("language", self.language.clone().into()), ("model", self.model.map(Engine::name).into()),
            ("runs", self.runs.iter().map(Run::to_json).collect::<Vec<_>>().into()), ("redo", self.redo.into()),
            ("error", self.error.map(|w| w.code()).into()), ("reason", self.error.map(|w| w.key()).into()),
            ("failedAt", self.failed_at.into()), ("requestId", self.request.as_str().into())])
    }

    fn from_json(j: &Json, id: &str) -> Option<Job> {
        if j.str("videoId")? != id { return None; }
        let text = |k: &str| j.str(k).unwrap_or("").to_string();
        let state = match j.str("state")? { "waiting" => State::Waiting, "downloading" => State::Downloading, "transcribing" => State::Transcribing, "failed" => State::Failed, _ => return None };
        Some(Job {
            video: Video { id: id.to_string(), title: text("title"), channel: text("channel"), seconds: j.num("duration")?, uploaded: text("uploadDate") },
            state, order: j.num("order")?, from: match j.str("from")? { "app" => From::App, "ai" => From::Ai, _ => return None },
            language: j.str("language").map(str::to_string), model: j.str("model").and_then(Engine::from_name),
            runs: j.get("runs").and_then(Json::as_arr).and_then(|r| r.iter().map(Run::from_json).collect()).unwrap_or_default(),
            redo: j.get("redo") == Some(&Json::Bool(true)), error: j.str("reason").map(Why::from_key), failed_at: j.num("failedAt"), request: text("requestId"),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part { pub start: f64, pub end: f64, pub segments: Vec<Heard> }

impl Part {
    pub fn to_json(&self, index: usize) -> Json {
        let one = |s: &Heard| obj([("start", s.start.into()), ("end", s.end.into()), ("text", s.text.as_str().into())]);
        obj([("index", index.into()), ("start", self.start.into()), ("end", self.end.into()), ("segments", self.segments.iter().map(one).collect::<Vec<_>>().into())])
    }

    pub fn from_json(j: &Json) -> Option<(usize, Part)> {
        let one = |s: &Json| Some(Heard { start: s.num("start")?, end: s.num("end")?, text: s.str("text")?.to_string() });
        let segments = j.get("segments")?.as_arr()?.iter().map(one).collect::<Option<_>>()?;
        Some((j.num("index")? as usize, Part { start: j.num("start")?, end: j.num("end")?, segments }))
    }
}

#[derive(Clone)]
pub struct Jobs { files: Files }

impl Jobs {
    pub fn new(files: Files) -> Jobs { Jobs { files } }

    fn dir(&self) -> PathBuf { self.files.data().join("jobs") }
    fn path(&self, id: &str) -> PathBuf { self.dir().join(format!("{id}.json")) }
    fn parts_path(&self, id: &str) -> PathBuf { self.dir().join(format!("{id}.parts")) }

    /// Reads the jobs in queue order. Broken files are moved to `broken/`, and the video IDs taken from their names are returned too.
    pub fn load(&self) -> io::Result<(Vec<Job>, Vec<String>)> {
        self.files.create_dir(&self.dir())?;
        let (mut jobs, mut broken) = (Vec::new(), Vec::new());
        for entry in std::fs::read_dir(self.dir())? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") { continue; }
            let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let job = std::fs::read(&path).ok().and_then(|b| Json::parse(std::str::from_utf8(&b).ok()?).ok()).and_then(|j| Job::from_json(&j, &id)).filter(|_| is_video_id(&id));
            match job {
                Some(job) => jobs.push(job),
                None => {
                    let to = self.files.create_dir(&self.dir().join("broken"))?;
                    self.files.rename(&path, &to.join(path.file_name().unwrap_or_default()))?;
                    broken.push(id);
                }
            }
        }
        jobs.sort_by(|a, b| a.order.total_cmp(&b.order));
        Ok((jobs, broken))
    }

    pub fn save(&self, job: &Job) -> io::Result<()> { self.files.write(&self.path(&job.video.id), format!("{}\n", job.to_json()).as_bytes()) }

    /// Removes the job, its chunks and its audio. The job file goes last, so an interrupted removal can be done again.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.forget_parts(id)?;
        self.forget_sound(id)?;
        self.gone(self.files.remove_file(&self.path(id)))
    }

    fn gone(&self, r: io::Result<()>) -> io::Result<()> { match r { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), r => r } }

    pub fn forget_parts(&self, id: &str) -> io::Result<()> { self.gone(self.files.remove_file(&self.parts_path(id))) }

    /// IDs of videos that still have audio, including partial downloads
    pub fn sounds(&self) -> std::collections::BTreeSet<String> {
        std::fs::read_dir(self.files.data().join("audio")).into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().to_string_lossy().split_once('.').map(|(id, _)| id.to_string())).filter(|id| is_video_id(id)).collect()
    }

    pub fn forget_sound(&self, id: &str) -> io::Result<()> {
        let dir = self.files.data().join("audio");
        let entries = match std::fs::read_dir(&dir) { Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()), e => e? };
        // Also removes partial files (.m4a.part, .wav.part, .ytdl)
        for entry in entries {
            let entry = entry?;
            if entry.file_name().to_string_lossy().strip_prefix(id).is_some_and(|rest| rest.starts_with('.')) { self.gone(self.files.remove_file(&entry.path()))?; }
        }
        Ok(())
    }

    pub fn add_part(&self, id: &str, index: usize, part: &Part) -> io::Result<()> {
        let mut f = self.files.append(&self.parts_path(id))?;
        f.write_all(format!("{}\n", part.to_json(index)).as_bytes())?;
        f.sync_data()
    }

    /// Reads the intact chunks in order. Drops everything from the first broken line on and trims the file to match.
    pub fn parts(&self, id: &str) -> io::Result<Vec<Part>> {
        let bytes = match std::fs::read(self.parts_path(id)) { Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()), b => b? };
        let (mut parts, mut good) = (Vec::new(), 0);
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            let part = line.strip_suffix(b"\n").and_then(|l| Json::parse(std::str::from_utf8(l).ok()?).ok()).and_then(|j| Part::from_json(&j));
            match part { Some((index, part)) if index == parts.len() => parts.push(part), _ => break }
            good += line.len();
        }
        if good < bytes.len() { self.files.write(&self.parts_path(id), &bytes[..good])?; }
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> Jobs {
        let files = Files::open().unwrap();
        let root = files.data().parent().unwrap().to_path_buf();
        let files = Files::sandbox(&root, name).unwrap();
        let jobs = Jobs::new(files.clone());
        if jobs.dir().exists() { files.remove_dir_all(&jobs.dir()).unwrap(); }
        files.create_dir(&jobs.dir()).unwrap();
        jobs
    }

    fn job(id: &str, order: f64) -> Job {
        Job { video: Video { id: id.into(), title: "뇌 \"🧠\"\n".into(), channel: "채널".into(), seconds: 12.5, uploaded: "2016-06-08".into() }, state: State::Failed, order, from: From::Ai,
            language: Some("ko".into()), model: Some(Engine::Tiny), runs: vec![Run { start: 0.0, end: 12.5, language: "ko".into() }], redo: true, error: Some(Why::Crashed), failed_at: Some(1_798_000_000_123.0), request: "r".into() }
    }

    #[test]
    fn jobs_come_back_in_order_and_broken_ones_step_aside() {
        let jobs = fresh("jobs");
        for (id, order) in [("bbbbbbbbbbb", 2.0), ("aaaaaaaaaaa", 3.0), ("ccccccccccc", 1.0)] { jobs.save(&job(id, order)).unwrap(); }
        for (name, text) in [("ddddddddddd.json", "{반쯤"), ("eeeeeeeeeee.json", "{}"), ("fffffffffff.json", ""), ("이상한 이름.json", "{}")] { jobs.files.write(&jobs.dir().join(name), text.as_bytes()).unwrap(); }
        let (loaded, mut broken) = jobs.load().unwrap();
        assert_eq!(loaded, [job("ccccccccccc", 1.0), job("bbbbbbbbbbb", 2.0), job("aaaaaaaaaaa", 3.0)]);
        broken.sort();
        assert_eq!(broken.len(), 4);
        assert_eq!(broken[..3], ["ddddddddddd", "eeeeeeeeeee", "fffffffffff"]);
        assert_eq!(jobs.load().unwrap().1.len(), 0, "한 번 옮기면 다시 나오지 않는다");
    }

    #[test]
    fn half_written_part_is_done_again() {
        let jobs = fresh("parts");
        let part = |n: f64| Part { start: n, end: n + 1.1, segments: vec![Heard { start: n, end: n + 1.0, text: "말 \"1\"".into() }] };
        for i in 0..3 { jobs.add_part("aaaaaaaaaaa", i, &part(i as f64)).unwrap(); }
        let path = jobs.parts_path("aaaaaaaaaaa");
        let whole = std::fs::read(&path).unwrap();
        for cut in [1, 5, 40] {
            jobs.files.write(&path, &whole[..whole.len() - cut]).unwrap();
            assert_eq!(jobs.parts("aaaaaaaaaaa").unwrap(), [part(0.0), part(1.0)]);
            jobs.add_part("aaaaaaaaaaa", 2, &part(2.0)).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), whole);
        }
    }

    #[test]
    fn removing_takes_everything_of_that_video_only() {
        let jobs = fresh("jobs-remove");
        let audio = jobs.files.create_dir(&jobs.files.data().join("audio")).unwrap();
        for id in ["aaaaaaaaaaa", "bbbbbbbbbbb"] {
            jobs.save(&job(id, 1.0)).unwrap();
            jobs.add_part(id, 0, &Part { start: 0.0, end: 1.0, segments: vec![] }).unwrap();
            for ext in ["m4a", "wav", "m4a.part"] { jobs.files.write(&audio.join(format!("{id}.{ext}")), b"").unwrap(); }
        }
        jobs.remove("aaaaaaaaaaa").unwrap();
        jobs.remove("aaaaaaaaaaa").unwrap();
        assert_eq!(jobs.load().unwrap().0.len(), 1);
        assert_eq!(std::fs::read_dir(&audio).unwrap().count(), 3);
        jobs.remove("bbbbbbbbbbb").unwrap();
        assert_eq!(std::fs::read_dir(&audio).unwrap().count(), 0);
    }
}
