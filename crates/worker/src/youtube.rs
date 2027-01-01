//! Gets video info and audio with yt-dlp. Never lets it read cookies or the user's settings.
use crate::child::Stop;
use crate::fail::{fail, Fail, Why};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use parrot_core::files::Files;
use parrot_core::json::Json;
use parrot_core::link::url_of;

#[derive(Clone, Debug, PartialEq)]
pub struct Video { pub id: String, pub title: String, pub channel: String, pub seconds: f64, pub uploaded: String }

impl Video {
    /// Whether we have the video info. A broken job file leaves only the video ID and a length of 0
    pub fn is_known(&self) -> bool { self.seconds > 0.0 }
}

pub struct YtDlp { files: Files }

impl YtDlp {
    pub fn new(files: Files) -> YtDlp { YtDlp { files } }

    /// Whether the downloader at this path runs. No answer within a minute counts as no.
    pub fn works(&self, tool: &Path, stop: &Stop) -> bool {
        let Ok(temp) = self.files.create_dir(&self.files.data().join("tmp")) else { return false };
        let mut c = Command::new(tool);
        c.args(["--ignore-config", "--no-plugin-dirs", "--version"]).env("TMPDIR", temp).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(mut run) = stop.spawn(&mut c) else { return false };
        let end = Instant::now() + Duration::from_secs(60);
        while let Ok(None) = run.child.try_wait() {
            if Instant::now() > end { run.kill(); break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        run.wait().is_ok_and(|s| s.success())
    }

    fn command(&self, id: &str) -> Result<Command, Fail> {
        let temp = self.files.create_dir(&self.files.data().join("tmp"))?;
        let mut c = Command::new(self.files.data().join("tools/yt-dlp"));
        c.args(["--ignore-config", "--no-plugin-dirs", "--no-remote-components", "--no-cookies", "--no-cookies-from-browser", "--no-cache-dir"])
            .args(["--no-playlist", "--color", "never", "--socket-timeout", "20", "--retries", "0", "--fragment-retries", "2", "--extractor-retries", "0"])
            .arg(url_of(id)).env("TMPDIR", temp).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        Ok(c)
    }

    pub fn info(&self, id: &str, stop: &Stop) -> Result<Video, Fail> {
        let mut run = stop.spawn(self.command(id)?.args(["--dump-json", "--skip-download"]))?;
        let errors = read_all(run.child.stderr.take());
        let mut out = Vec::new();
        run.child.stdout.take().expect("pipe").read_to_end(&mut out)?;
        let status = run.wait()?;
        stop.check()?;
        if !status.success() { return Err(why(&errors.join().unwrap_or_default())); }
        let text = String::from_utf8_lossy(&out);
        let json = Json::parse(text.trim()).or_else(|e| fail(Why::Unreadable, e))?;
        // Queuing another video's info would not match the video that was asked for
        video(&json).and_then(|v| if v.id == id { Ok(v) } else { fail(Why::Unreadable, format!("got the details of another video: {}", v.id)) })
    }

    /// Downloads only the audio in the original language. Resumes a partial download. `progress` receives the fraction done (0 to 1).
    pub fn sound(&self, id: &str, stop: &Stop, progress: &mut dyn FnMut(f64)) -> Result<PathBuf, Fail> {
        let dir = self.files.create_dir(&self.files.data().join("audio"))?;
        let path = self.files.for_others(&dir.join(format!("{id}.m4a")))?;
        if path.is_file() { return Ok(path); }
        // For videos dubbed in several languages, yt-dlp prefers the original audio
        let mut command = self.command(id)?;
        command.args(["--format", "bestaudio[ext=m4a]", "--fixup", "never", "--no-mtime", "--quiet", "--progress", "--newline"])
            .args(["--progress-template", "download:%(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s", "--output"]).arg(&path);
        let mut run = stop.spawn(&mut command)?;
        let errors = read_all(run.child.stderr.take());
        for line in BufReader::new(run.child.stdout.take().expect("pipe")).lines().map_while(Result::ok) {
            if let Some(p) = part_done(&line) { progress(p); }
        }
        let status = run.wait()?;
        stop.check()?;
        if !status.success() { return Err(why(&errors.join().unwrap_or_default())); }
        if !path.is_file() { return fail(Why::Unreadable, "no audio file was made"); }
        Ok(path)
    }
}

/// Reads stderr on its own thread. Otherwise the pipe fills up and the program hangs.
fn read_all(from: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || { let mut b = Vec::new(); if let Some(mut f) = from { let _ = f.read_to_end(&mut b); } String::from_utf8_lossy(&b).into_owned() })
}

fn part_done(line: &str) -> Option<f64> {
    let mut n = line.split(' ').map(|w| w.parse::<f64>().ok());
    let (done, total, guess) = (n.next()??, n.next()?, n.next()?);
    let total = total.or(guess).filter(|t| *t > 0.0)?;
    Some((done / total).clamp(0.0, 1.0))
}

fn video(json: &Json) -> Result<Video, Fail> {
    let text = |k: &str| json.str(k).unwrap_or("").to_string();
    if matches!(json.str("live_status"), Some("is_live" | "is_upcoming" | "post_live")) { return fail(Why::Live, ""); }
    let (Some(id), Some(seconds)) = (json.str("id"), json.num("duration")) else { return fail(Why::Unreadable, "no video ID or length") };
    let d = text("upload_date");
    let uploaded = if d.len() == 8 && d.is_ascii() { format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..]) } else { String::new() };
    let channel = json.str("channel").or(json.str("uploader")).unwrap_or("").to_string();
    Ok(Video { id: id.to_string(), title: text("title"), channel, seconds, uploaded })
}

/// Works out the reason from yt-dlp's errors. If the video is blocked, needs a login or isn't allowed in this country, we report it and don't look for a way around.
fn why(errors: &str) -> Fail {
    let line = errors.lines().find(|l| l.starts_with("ERROR:")).or_else(|| errors.lines().last()).unwrap_or("no reason given");
    let has = |words: &[&str]| { let l = line.to_lowercase(); words.iter().any(|w| l.contains(w)) };
    // The first match wins, so the order matters: the "private video" error also mentions signing in
    let reason = if has(&["no space left on device", "disk quota exceeded"]) { Why::NoSpace }
        else if has(&["private video", "video is private"]) { Why::Private }
        else if has(&["in your country", "in your location", "geo restrict", "geo-restrict"]) { Why::Country }
        else if has(&["not a bot", "http error 403", "http error 429", "too many requests", "rate-limited", "content isn't available, try again later"]) { Why::Blocked }
        else if has(&["confirm your age", "age-restricted", "members-only", "members only", "join this channel", "requires payment", "sign in", "login required", "log in"]) { Why::Login }
        else if has(&["live event will begin", "premieres in", "live event has ended"]) { Why::Live }
        else if has(&["video unavailable", "video is unavailable", "recording is not available", "has been removed", "no longer available", "account associated with this video has been terminated", "video is not available", "does not exist"]) { Why::Removed }
        else if has(&["failed to resolve", "getaddrinfo", "network is unreachable", "timed out", "connection refused", "connection reset", "connection aborted", "unable to connect", "remote end closed", "incompleteread", "ssl:", "http error 5"]) { Why::Offline }
        else if has(&["unable to extract", "failed to extract", "failed to parse", "requested format is not available", "no video formats found", "signature"]) { Why::Unreadable }
        else { Why::Unknown };
    Fail::Because(reason, line.to_string())
}

/// Saves the video's thumbnail. `true` if it was downloaded, `false` if it was already there
pub fn thumb(files: &Files, id: &str) -> std::io::Result<bool> {
    let dir = files.create_dir(&files.data().join("thumbs"))?;
    let path = dir.join(format!("{id}.jpg"));
    if path.is_file() { return Ok(false); }
    let part = files.for_others(&dir.join(format!("{id}.part")))?;
    let done = Command::new("/usr/bin/curl").args(["--disable", "--silent", "--fail", "--max-time", "10", "--max-filesize", "1000000", "--proto", "=https", "--output"]).arg(&part)
        .arg(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    let good = done.success() && std::fs::read(&part).is_ok_and(|b| b.starts_with(&[0xff, 0xd8]));
    if good { files.rename(&part, &path)?; return Ok(true); }
    if part.is_file() { files.remove_file(&part)?; }
    Err(std::io::Error::other("couldn’t download the thumbnail"))
}

/// Converts the audio to what the model takes (16 kHz, mono).
pub fn convert(files: &Files, m4a: &Path, stop: &Stop) -> Result<PathBuf, Fail> {
    let wav = files.for_others(&m4a.with_extension("wav"))?;
    let half = files.for_others(&m4a.with_extension("wav.part"))?;
    let mut run = stop.spawn(Command::new("/usr/bin/afconvert").args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"]).arg(m4a).arg(&half).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()))?;
    let errors = read_all(run.child.stderr.take());
    let status = run.wait()?;
    stop.check()?;
    if !status.success() {
        // If it failed for lack of space, the audio itself is fine. An hour takes about 115 MB
        if files.free_space(files.data())? < 50_000_000 { return fail(Why::NoSpace, "no space to convert the audio"); }
        // If broken audio were kept, every retry would fail
        files.remove_file(m4a)?;
        return fail(Why::Unknown, format!("couldn’t convert the audio: {}", errors.join().unwrap_or_default().trim()));
    }
    files.rename(&half, &wav)?;
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_video_info() {
        let j = |t: &str| video(&Json::parse(t).unwrap());
        let v = j(r#"{"id":"UWq0icuSTnw","title":"뇌","channel":"카오스","duration":1803,"upload_date":"20160608","live_status":"was_live"}"#).unwrap();
        assert_eq!((v.uploaded.as_str(), v.seconds, v.channel.as_str()), ("2016-06-08", 1803.0, "카오스"));
        for live in ["is_live", "is_upcoming"] { assert_eq!(j(&format!(r#"{{"id":"a","duration":1,"live_status":"{live}"}}"#)).unwrap_err(), Fail::Because(Why::Live, String::new())); }
        assert!(matches!(j(r#"{"id":"UWq0icuSTnw"}"#), Err(Fail::Because(Why::Unreadable, _))));
        assert_eq!(j(r#"{"id":"a","duration":1,"upload_date":"한글날"}"#).unwrap().uploaded, "");
    }

    #[test]
    fn tells_reasons_apart() {
        for (line, reason) in [
            ("ERROR: [youtube] yZIXLfi8CZQ: Private video. If the owner of this video has granted you access, please sign in. Use --cookies-from-browser", Why::Private),
            ("ERROR: [youtube] aaaaaaaaaaa: This video is unavailable", Why::Removed),
            ("ERROR: [youtube] a: Video unavailable. This video has been removed by the uploader", Why::Removed),
            ("ERROR: [youtube] a: This live stream recording is not available.", Why::Removed),
            ("ERROR: [youtube] a: Video unavailable. The uploader has not made this video available in your country", Why::Country),
            ("ERROR: [youtube] a: Sign in to confirm your age. This video may be inappropriate for some users. Use --cookies", Why::Login),
            ("ERROR: [youtube] a: Join this channel to get access to members-only content like this video", Why::Login),
            ("ERROR: [youtube] a: Sign in to confirm you’re not a bot. Use --cookies-from-browser", Why::Blocked),
            ("ERROR: unable to download video data: HTTP Error 403: Forbidden", Why::Blocked),
            ("ERROR: [youtube] a: Unable to download API page: HTTP Error 429: Too Many Requests", Why::Blocked),
            ("ERROR: [youtube] a: Unable to download API page: ('Unable to connect to proxy', NewConnectionError(\"[Errno 61] Connection refused\"))", Why::Offline),
            ("ERROR: [youtube] a: Unable to download API page: Failed to resolve 'www.youtube.com' ([Errno 8] nodename nor servname provided)", Why::Offline),
            ("ERROR: [youtube] a: Requested format is not available. Use --list-formats", Why::Unreadable),
            ("ERROR: unable to write data: [Errno 28] No space left on device", Why::NoSpace),
            ("ERROR: 처음 보는 말", Why::Unknown),
            ("", Why::Unknown),
        ] { assert!(matches!(why(&format!("WARNING: 다른 말\n{line}")), Fail::Because(r, _) if r == reason), "{line}: {:?}", why(line)); }
    }

    #[test]
    fn reads_progress() {
        assert_eq!(part_done("50 200 NA"), Some(0.25));
        assert_eq!(part_done("50 NA 100.5"), Some(50.0 / 100.5));
        for bad in ["", "NA NA NA", "50 NA NA", "50 0 NA", "이상한 말"] { assert_eq!(part_done(bad), None); }
    }
}
