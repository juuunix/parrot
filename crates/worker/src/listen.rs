//! Transcription. Runs in a separate process started by the worker, so a crash doesn't take the worker down and its memory is freed when it ends.
//!
//! The process writes one JSON value per line to stdout. When stdin closes the parent has died, so it exits.
use crate::chunks::{chunks, quietest, speech};
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use crate::jobs::Part;
use crate::text::repeats;
use crate::wav::{Wav, RATE};
use crate::whisper::{Heard, Model, Vad, VAD_WINDOW};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::model::{MODEL, VAD};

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
    Language(String),
    Part(usize, Part),
}

impl News {
    fn to_json(&self) -> Json {
        match self {
            // Written as raw bits, because decimal text could change the values
            News::Probs(p) => obj([("probs", p.iter().map(|p| format!("{:08x}", p.to_bits())).collect::<String>().into())]),
            News::Speech { seconds, spans } => obj([("speech", (*seconds).into()), ("spans", spans.iter().map(|s| vec![s.0, s.1]).collect::<Vec<_>>().into())]),
            News::Language(l) => obj([("language", l.as_str().into())]),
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
        if let Some(l) = j.str("language") { return Some(News::Language(l.to_string())); }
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
fn new_probs(wav: &Wav, vad: &Path) -> Result<Vec<f32>, String> {
    let mut vad = Vad::open(vad)?;
    let (mut probs, piece) = (Vec::new(), VAD_WINDOW * 1000);
    for from in (0..wav.len()).step_by(piece) { probs.extend(vad.next(&wav.read(from, from + piece).map_err(|e| e.to_string())?)?); }
    Ok(probs)
}

/// Exits as soon as stdin closes because the parent died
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

/// Work done in the transcription process. The first `skip` chunks are already transcribed, so they are skipped.
pub fn child(wav: &Path, model: &Path, vad: &Path, skip: usize, language: Option<&str>) -> Result<(), String> {
    end_with_parent();
    let read = |w: &Wav, a: f64, b: f64| w.read((a * RATE as f64) as usize, (b * RATE as f64) as usize).map_err(|e| e.to_string());

    let saved = probs_path(wav, vad);
    let wav = Wav::open(wav).map_err(|e| e.to_string())?;
    let step = VAD_WINDOW as f64 / RATE as f64;
    let probs = if let Some(probs) = saved_probs(&saved, wav.len()) { probs } else {
        let probs = new_probs(&wav, vad)?;
        tell(News::Probs(probs.clone()))?;
        probs
    };
    let spans = speech(&probs, step);
    let parts = chunks(&spans, &probs, step);
    tell(News::Speech { seconds: spans.iter().fold(0.0, |sum, s| sum + s.1 - s.0), spans: parts.clone() })?;
    let Some(&first) = parts.first() else { return Ok(()) };

    let mut model = Model::open(model)?;
    let language = match language { Some(l) => l.to_string(), None => model.language(&read(&wav, first.0, first.1)?).ok_or("couldn’t detect the language")? };
    tell(News::Language(language.clone()))?;

    let mut hear = |a: f64, b: f64| -> Result<Vec<Heard>, String> {
        let found = model.transcribe(&read(&wav, a, b)?, &language)?;
        Ok(found.into_iter().map(|h| Heard { start: (a + h.start).min(b), end: (a + h.end).min(b), text: h.text }).collect())
    };
    for (index, &(start, end)) in parts.iter().enumerate().skip(skip) {
        let mut segments = hear(start, end)?;
        if repeats(&segments) {
            let length = end - start;
            let middle = quietest(&probs, step, start + length * 0.3, end - length * 0.3);
            segments = hear(start, middle)?;
            segments.extend(hear(middle, end)?);
        }
        tell(News::Part(index, Part { start, end, segments }))?;
    }
    Ok(())
}

/// Called from the worker. Calls `news` for each event. If `news` returns `false`, stops and returns `false`; returns `true` when it runs to the end.
pub fn run(files: &Files, wav: &Path, skip: usize, language: Option<&str>, stop: &Stop, news: &mut dyn FnMut(News) -> Result<bool, Fail>) -> Result<bool, Fail> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("listen").arg(wav).arg(files.data().join(MODEL.0)).arg(files.data().join(VAD.0)).arg(skip.to_string()).arg(language.unwrap_or("auto"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut run = stop.spawn(&mut command)?;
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
        for n in [News::Probs(vec![0.0, 0.1 + 0.2, 1.0 / 3.0, 1.0]), News::Speech { seconds: 12.5, spans: vec![(0.1 + 0.2, 28.0)] }, News::Language("ko".into()),
            News::Part(2, Part { start: 1.25, end: 9.0, segments: vec![Heard { start: 1.5, end: 2.0, text: "그는 \"뇌\"라고\n했다 🧠".into() }] })] {
            let line = n.to_json().to_string();
            assert!(!line.contains('\n'));
            assert_eq!(News::from_json(&Json::parse(&line).unwrap()), Some(n));
        }
        assert_eq!(News::from_json(&obj([])), None);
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
