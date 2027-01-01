//! Transcription. Runs in a separate process started by the worker, so a crash doesn't take the worker down and its memory is freed when it ends.
//!
//! The process writes one JSON value per line to stdout. When stdin closes the parent has died, so it exits.
use crate::chunks::{chunks, quietest, speech, Span};
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use crate::jobs::{Engine, Part};
use crate::spoken::{pieces, runs, Run};
use crate::text::{repeats, sentence_ended};
use crate::wav::{Wav, RATE};
use crate::whisper::{Heard, Model, Vad, VAD_WINDOW};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::model::{pack_for, LID, MODEL, VAD};

/// With less speech than this in the whole video, we don't transcribe
const LEAST_SPEECH: f64 = 5.0;
/// After this long without output, the process counts as stuck
const LONGEST_SILENCE: Duration = Duration::from_secs(300);

fn longest_silence() -> Duration {
    // Lets dev builds test this without waiting five minutes
    #[cfg(not(feature = "installed"))]
    if let Some(s) = std::env::var("YTS_SILENCE").ok().and_then(|v| v.parse().ok()) { return Duration::from_secs(s); }
    LONGEST_SILENCE
}

/// What the transcription process reports
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// Speech probabilities. Sent only when newly computed; saving them lets the next run skip this step
    Probs(Vec<f32>),
    /// Seconds of speech, and the start and end of each chunk
    Speech { seconds: f64, spans: Vec<(f64, f64)> },
    /// How much of finding the languages is done, 0 to 1. While transcribing it only shows that the process is still working
    Checked(f64),
    /// Which language is spoken where
    Runs(Vec<Run>),
    Part(usize, Part),
}

impl News {
    fn to_json(&self) -> Json {
        match self {
            // Written as raw bits, because decimal text could change the values
            News::Probs(p) => obj([("probs", p.iter().map(|p| format!("{:08x}", p.to_bits())).collect::<String>().into())]),
            News::Speech { seconds, spans } => obj([("speech", (*seconds).into()), ("spans", spans.iter().map(|s| vec![s.0, s.1]).collect::<Vec<_>>().into())]),
            News::Checked(done) => obj([("checked", (*done).into())]),
            News::Runs(runs) => obj([("runs", runs.iter().map(Run::to_json).collect::<Vec<_>>().into())]),
            News::Part(index, part) => part.to_json(*index),
        }
    }

    fn from_json(j: &Json) -> Option<News> {
        if let Some(bits) = j.str("probs") {
            let one = |c: &[u8]| Some(f32::from_bits(u32::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()?));
            return bits.as_bytes().chunks(8).map(one).collect::<Option<_>>().map(News::Probs);
        }
        if let Some(seconds) = j.num("speech") {
            let spans = j.get("spans")?.as_arr()?.iter().map(|s| match s.as_arr()? { [a, b] => Some((a.as_num()?, b.as_num()?)), _ => None });
            return Some(News::Speech { seconds, spans: spans.collect::<Option<_>>()? });
        }
        if let Some(done) = j.num("checked") { return Some(News::Checked(done)); }
        if let Some(runs) = j.get("runs") {
            return runs.as_arr()?.iter().map(Run::from_json).collect::<Option<_>>().map(News::Runs);
        }
        Part::from_json(j).map(|(index, part)| News::Part(index, part))
    }
}

/// Where the speech probabilities are saved. They sit next to the audio and are deleted with it. The name includes the speech detection model, so a new model means computing them again.
pub fn probs_path(wav: &Path, vad: &Path) -> PathBuf { wav.with_extension(format!("{}.probs", vad.file_stem().unwrap_or_default().to_string_lossy())) }

pub fn probs_bytes(probs: &[f32]) -> Vec<u8> { probs.iter().flat_map(|p| p.to_le_bytes()).collect() }

/// Saved probabilities. Not used if they are broken or don't fit the length of the audio.
fn saved_probs(path: &Path, samples: usize) -> Option<Vec<f32>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() != samples.div_ceil(VAD_WINDOW) * 4 { return None; }
    let probs: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    probs.iter().all(|p| (0.0..=1.0).contains(p)).then_some(probs)
}

/// Speech probabilities, computed from the start of the audio
fn new_probs(wav: &Wav, vad: &Path, done: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<Vec<f32>, String> {
    let mut vad = Vad::open(vad)?;
    let (mut probs, piece) = (Vec::new(), VAD_WINDOW * 1000);
    for from in (0..wav.len()).step_by(piece) {
        probs.extend(vad.next(&wav.read(from, from + piece).map_err(|e| e.to_string())?)?);
        done(((from + piece) as f64 / wav.len() as f64).min(1.0))?;
    }
    Ok(probs)
}

/// Exits as soon as stdin closes because the parent died. Nothing else may read from stdin after this
fn end_with_parent() {
    std::thread::spawn(|| {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        // Running cleanup code mid-computation crashes while the GPU is torn down, and macOS leaves a crash report in the home folder
        extern "C" { fn _exit(code: i32) -> !; }
        // SAFETY: never returns. Everything worth keeping was already flushed line by line
        unsafe { _exit(0) }
    });
}

fn tell(news: News) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", news.to_json()).and_then(|()| out.flush()).map_err(|e| e.to_string())
}

/// Speech probabilities of the whole recording. Reports them if they had to be computed.
fn probs_of(path: &Path, wav: &Wav, vad: &Path, done: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<Vec<f32>, String> {
    if let Some(probs) = saved_probs(&probs_path(path, vad), wav.len()) { return Ok(probs); }
    let probs = new_probs(wav, vad, done)?;
    tell(News::Probs(probs.clone()))?;
    Ok(probs)
}

/// The sound between two times in seconds
fn sound(wav: &Wav, from: f64, to: f64) -> Result<Vec<f32>, String> {
    let at = |seconds: f64| (seconds * RATE as f64) as usize;
    wav.read(at(from), at(to)).map_err(|e| e.to_string())
}

/// How much of the time for finding the languages goes to finding speech
const FINDING_SPEECH: f64 = 0.65;

/// Finds which language is spoken where, in its own process like `child`
pub fn plan(path: &Path, vad: &Path, lid: &Path) -> Result<(), String> {
    end_with_parent();
    let wav = Wav::open(path).map_err(|e| e.to_string())?;
    let spans = speech(&probs_of(path, &wav, vad, &mut |p| tell(News::Checked(p * FINDING_SPEECH)))?, VAD_WINDOW as f64 / RATE as f64);
    tell(News::Speech { seconds: spans.iter().map(|s| s.1 - s.0).sum(), spans: Vec::new() })?;
    let lid = parrot_tiny::Lid::open(lid)?;
    let pieces = pieces(&spans);
    let heard = pieces.iter().enumerate().map(|(i, &(a, b))| {
        let odds = lid.hear(&sound(&wav, a, b)?);
        let (at, &p) = odds.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).ok_or("the language model knows no languages")?;
        // Regional variants share one model
        let language = lid.languages()[at].split(['-', '_']).next().unwrap_or_default().to_string();
        tell(News::Checked(FINDING_SPEECH + (1.0 - FINDING_SPEECH) * (i + 1) as f64 / pieces.len() as f64))?;
        Ok(((a, b), Some(language).filter(|l| l != "other"), p))
    }).collect::<Result<Vec<_>, String>>()?;
    tell(News::Runs(runs(&heard, wav.len() as f64 / RATE as f64)))
}

/// What to transcribe, with which model, and how much of it is done
pub struct Order<'a> { pub engine: Engine, pub runs: &'a [Run], pub parts: &'a [Part] }

/// The model file for a run
fn file_for(engine: Engine, language: &str) -> Result<&'static str, String> {
    match engine { Engine::Whisper => Ok(MODEL.0), Engine::Tiny => pack_for(language).map(|p| p.file.0).ok_or_else(|| format!("no model for {language}")) }
}

/// Whisper doesn't know every language we can detect. Gives the closest one it does
fn for_whisper(language: &str) -> &str { match language { "ky" => "kk", "kmr" => "tr", "ckb" => "fa", "or" => "bn", l => l } }

impl Order<'_> {
    fn to_json(&self, files: &Files) -> Result<Json, String> {
        let runs = self.runs.iter().map(|r| {
            let language = if self.engine == Engine::Whisper { for_whisper(&r.language) } else { &r.language };
            let Json::Obj(mut run) = (Run { language: language.to_string(), ..r.clone() }).to_json() else { return Err("not a run".to_string()) };
            run.push(("model".into(), files.data().join(file_for(self.engine, &r.language)?).to_string_lossy().into_owned().into()));
            Ok(Json::Obj(run))
        }).collect::<Result<Vec<_>, _>>()?;
        let last = self.parts.last();
        // Whether what is written so far ends with a whole sentence
        let whole = last.and_then(|p| p.segments.last()).is_none_or(|s| sentence_ended(&s.text));
        Ok(obj([("engine", self.engine.name().into()), ("runs", runs.into()), ("kept", self.parts.len().into()), ("end", last.map(|p| p.end).into()), ("whole", whole.into())]))
    }
}

/// Work done in the transcription process. Goes on after the chunks that are already done.
///
/// The order is the first line of stdin. With thousands of changes of language it is too long for an argument.
pub fn child(path: &Path, vad: &Path) -> Result<(), String> {
    let mut order = String::new();
    std::io::stdin().read_line(&mut order).map_err(|e| e.to_string())?;
    end_with_parent();
    let order = Json::parse(&order).map_err(|e| format!("{e:?}"))?;
    let run = |r: &Json| Some((Run::from_json(r)?, PathBuf::from(r.str("model")?)));
    let runs: Vec<(Run, PathBuf)> = order.get("runs").and_then(Json::as_arr).and_then(|r| r.iter().map(run).collect()).ok_or("no languages given")?;
    let (kept, end) = (order.num("kept").unwrap_or(0.0) as usize, order.num("end"));
    let wav = Wav::open(path).map_err(|e| e.to_string())?;
    let probs = probs_of(path, &wav, vad, &mut |p| tell(News::Checked(p)))?;
    match order.str("engine").and_then(Engine::from_name).ok_or("unknown model")? {
        Engine::Whisper => with_whisper(&wav, &probs, &runs, kept),
        Engine::Tiny => with_tiny(&wav, &probs, &runs, kept, end.map(|e| (e, order.get("whole") == Some(&Json::Bool(true))))),
    }
}

fn with_whisper(wav: &Wav, probs: &[f32], runs: &[(Run, PathBuf)], skip: usize) -> Result<(), String> {
    let step = VAD_WINDOW as f64 / RATE as f64;
    let spans = speech(probs, step);
    let mut parts = Vec::new();
    for (run, _) in runs {
        let inside: Vec<Span> = spans.iter().map(|s| (s.0.max(run.start), s.1.min(run.end))).filter(|s| s.1 > s.0).collect();
        parts.extend(chunks(&inside, probs, step).into_iter().map(|p| (p, run.language.as_str())));
    }
    tell(News::Speech { seconds: spans.iter().map(|s| s.1 - s.0).sum(), spans: parts.iter().map(|p| p.0).collect() })?;
    let Some((_, file)) = runs.first().filter(|_| parts.len() > skip) else { return Ok(()) };
    let mut model = Model::open(file)?;
    for (index, &((start, end), language)) in parts.iter().enumerate().skip(skip) {
        let mut hear = |a: f64, b: f64| -> Result<Vec<Heard>, String> {
            let found = model.transcribe(&sound(wav, a, b)?, language)?;
            Ok(found.into_iter().map(|h| Heard { start: (a + h.start).min(b), end: (a + h.end).min(b), text: h.text }).collect())
        };
        let mut segments = hear(start, end)?;
        if repeats(&segments) {
            let length = end - start;
            let middle = quietest(probs, step, start + length * 0.3, end - length * 0.3);
            segments = hear(start, middle)?;
            segments.extend(hear(middle, end)?);
        }
        tell(News::Part(index, Part { start, end, segments }))?;
    }
    Ok(())
}

/// `done`: where the finished chunks end, and whether that is the end of a sentence
fn with_tiny(wav: &Wav, probs: &[f32], runs: &[(Run, PathBuf)], kept: usize, done: Option<(f64, bool)>) -> Result<(), String> {
    let mut index = kept;
    let mut open: Option<(&Path, parrot_tiny::Model)> = None;
    for (run, file) in runs.iter().filter(|(r, _)| done.is_none_or(|d| d.0 < r.end - 0.02)) {
        // One at a time, to keep memory low. Loading takes less than half a second
        if open.as_ref().is_some_and(|o| o.0 != file) { drop(open.take()); }
        let (_, model) = match &mut open { Some(o) => o, none => none.insert((file, parrot_tiny::Model::open(file)?)) };
        let language = model.language(&run.language).ok_or_else(|| format!("the model doesn’t know {}", run.language))?;
        let flags = parrot_tiny::flags(probs, VAD_WINDOW, model.speech);
        // Hours of sound without a word give no chunks. Say at every read that we are still working
        let read = |a: usize, b: usize| { tell(News::Checked(b as f64 / wav.len() as f64))?; wav.read(a, b).map_err(|e| e.to_string()) };
        let mut hearing = parrot_tiny::Hearing::new(model, language, &flags, &read, (run.start, run.end), done.filter(|d| d.0 > run.start));
        while let Some(piece) = hearing.next_piece()? {
            tell(News::Part(index, Part { start: piece.start, end: piece.end, segments: sentences(&piece.words) }))?;
            index += 1;
        }
    }
    Ok(())
}

/// Puts words together into sentences
fn sentences(words: &[parrot_tiny::Word]) -> Vec<Heard> {
    let mut out: Vec<Heard> = Vec::new();
    let mut open = false;
    for w in words {
        match out.last_mut().filter(|_| open) {
            Some(s) => { if !w.joined { s.text.push(' '); } s.text.push_str(&w.text); s.end = w.end; }
            None => out.push(Heard { start: w.start, end: w.end, text: w.text.clone() }),
        }
        open = !sentence_ended(&w.text);
    }
    out
}

type Tell<'a> = dyn FnMut(News) -> Result<bool, Fail> + 'a;

/// Finds which language is spoken where
pub fn find_runs(files: &Files, wav: &Path, stop: &Stop, news: &mut Tell) -> Result<bool, Fail> {
    start(&["plan".as_ref(), wav.as_os_str(), files.data().join(VAD.0).as_os_str(), files.data().join(LID.0).as_os_str()], "", stop, news)
}

/// Transcribes what `order` leaves to do
pub fn run(files: &Files, wav: &Path, order: &Order, stop: &Stop, news: &mut Tell) -> Result<bool, Fail> {
    let order = order.to_json(files).or_else(|e| fail(Why::Unknown, e))?.to_string();
    start(&["listen".as_ref(), wav.as_os_str(), files.data().join(VAD.0).as_os_str()], &format!("{order}\n"), stop, news)
}

/// Runs this program for one of the above, with `input` as the start of its stdin. Calls `news` for each event. If `news` returns `false`, stops and returns `false`; returns `true` when it runs to the end.
fn start(args: &[&std::ffi::OsStr], input: &str, stop: &Stop, news: &mut Tell) -> Result<bool, Fail> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut run = stop.spawn(&mut command)?;
    // If it died already, reading from it below tells why. Stdin stays open until it ends
    let _ = run.child.stdin.as_mut().expect("pipe").write_all(input.as_bytes());
    let out = BufReader::new(run.child.stdout.take().expect("pipe"));
    let mut errors = run.child.stderr.take().expect("pipe");
    let errors = std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = errors.read_to_end(&mut all);
        String::from_utf8_lossy(&all).trim().to_string()
    });
    let (tx, lines) = channel();
    std::thread::spawn(move || for line in out.lines() { if tx.send(line).is_err() { break; } });
    loop {
        let line = match lines.recv_timeout(longest_silence()) {
            Ok(line) => line?,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => { run.kill(); return fail(Why::Crashed, "no answer for a long time"); }
        };
        let Some(heard) = Json::parse(&line).ok().as_ref().and_then(News::from_json) else { return fail(Why::Crashed, "the transcriber sent something unreadable") };
        if matches!(heard, News::Speech { seconds, .. } if seconds < LEAST_SPEECH) { return fail(Why::Empty, "almost no speech"); }
        if !news(heard)? { return Ok(false); }
    }
    let status = run.wait()?;
    stop.check()?;
    if status.success() { Ok(true) } else { fail(Why::Crashed, format!("{status} {}", errors.join().unwrap_or_default())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_survives_the_trip() {
        for n in [News::Probs(vec![0.0, 0.1 + 0.2, 1.0 / 3.0, 1.0]), News::Speech { seconds: 12.5, spans: vec![(0.1 + 0.2, 28.0)] },
            News::Checked(0.65), News::Runs(vec![Run { start: 0.0, end: 0.1 + 0.2, language: "ko".into() }]),
            News::Part(2, Part { start: 1.25, end: 9.0, segments: vec![Heard { start: 1.5, end: 2.0, text: "그는 \"뇌\"라고\n했다 🧠".into() }] })] {
            let line = n.to_json().to_string();
            assert!(!line.contains('\n'));
            assert_eq!(News::from_json(&Json::parse(&line).unwrap()), Some(n));
        }
        assert_eq!(News::from_json(&obj([])), None);
    }

    #[test]
    fn every_language_has_a_name_and_works_with_whisper() {
        for l in parrot_core::model::PACKS.iter().flat_map(|p| p.languages) {
            assert!(parrot_core::lang::is_known(l) && parrot_core::lang::whisper_knows(for_whisper(l)), "위스퍼가 모르는 말: {l}");
            assert_ne!(parrot_core::lang::name(l), *l, "이름이 없는 말");
        }
    }

    #[test]
    fn words_become_sentences() {
        let w = |text: &str, start: f64, joined: bool| parrot_tiny::Word { text: text.into(), start, end: start + 0.5, joined };
        let s = sentences(&[w("왕", 1.0, false), w("과", 1.5, true), w("왕비.", 2.0, false), w("그리고", 4.0, false)]);
        assert_eq!(s, [Heard { start: 1.0, end: 2.5, text: "왕과 왕비.".into() }, Heard { start: 4.0, end: 4.5, text: "그리고".into() }]);
    }

    #[test]
    fn saved_probs_are_used_only_when_they_fit_the_sound() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "listen-probs").unwrap();
        let wav = files.create_dir(&files.data().join("audio")).unwrap().join("aaaaaaaaaaa.wav");
        let path = probs_path(&wav, Path::new("models/ggml-silero-v6.2.0.bin"));
        assert_eq!(path.file_name().unwrap(), "aaaaaaaaaaa.ggml-silero-v6.2.0.probs");
        let probs = vec![0.0, 0.1 + 0.2, 1.0];
        assert_eq!(saved_probs(&path, VAD_WINDOW * 3), None);
        files.write(&path, &probs_bytes(&probs)).unwrap();
        // The last window may be short
        assert_eq!(saved_probs(&path, VAD_WINDOW * 2 + 1), Some(probs.clone()));
        assert_eq!(saved_probs(&path, VAD_WINDOW * 3 + 1), None, "길이가 다른 소리");
        files.write(&path, &probs_bytes(&[0.5, f32::NAN, 0.5])).unwrap();
        assert_eq!(saved_probs(&path, VAD_WINDOW * 3), None, "깨진 파일");
        crate::jobs::Jobs::new(files.clone()).forget_sound("aaaaaaaaaaa").unwrap();
        assert!(!path.exists(), "소리와 함께 지운다");
    }
}
