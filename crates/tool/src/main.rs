//! Command line tool for AI agents. Results go to stdout, progress to stderr.
use std::process::ExitCode;
use parrot_core::client::{Client, Trouble};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::link::{url_of, video_id};

const HELP: &str = "Usage:
  parrot get <YouTube link>    Print where the transcript file is. Waits for a new video to be transcribed
  parrot find <words>          Search titles, channel names and what was said
  parrot again <YouTube link> [--language ko]
                               Transcribe a video again. The old transcript goes to the Trash
  parrot download <YouTube link>
                               Download the model a video needs, then transcribe it. Only after the user said yes
  parrot trash <YouTube link>  Move a transcript to the Trash
  parrot list                  List the 20 most recent transcripts";

/// Exit codes
const FAILED: u8 = 1;
const WRONG_USE: u8 = 2;
const NOT_READY: u8 = 3;
const ASK_FIRST: u8 = 4;

/// Why a command ended without a transcript
#[derive(Debug)]
enum End {
    Trouble(Trouble),
    /// The video needs a model the user hasn't agreed to download
    Ask(String),
}
impl From<Trouble> for End { fn from(t: Trouble) -> End { End::Trouble(t) } }
impl From<std::io::Error> for End { fn from(e: std::io::Error) -> End { End::Trouble(e.into()) } }

struct Session { files: Files, client: Client }

impl Session {
    fn open() -> Result<Session, Trouble> {
        let files = Files::open()?;
        let client = Client::connect(&files, "ai")?;
        Ok(Session { files, client })
    }

    /// If the connection drops, wakes the worker again and repeats the request. Sending the same request twice has the same result as once.
    fn call(&mut self, method: &str, params: Json) -> Result<Json, Trouble> {
        for _ in 0..3 {
            match self.client.call(method, params.clone()) { Err(Trouble::Lost(_)) => self.client = Client::reconnect(&self.files, "ai")?, done => return done }
        }
        self.client.call(method, params)
    }
}

/// Optional values. A missing one reads as empty, 0 or false
fn text<'a>(j: &'a Json, key: &str) -> &'a str { j.str(key).unwrap_or("") }
fn number(j: &Json, key: &str) -> f64 { j.num(key).unwrap_or(0.0) }
fn flag(j: &Json, key: &str) -> bool { j.get(key).and_then(Json::as_bool) == Some(true) }
fn items<'a>(j: &'a Json, key: &str) -> &'a [Json] { j.get(key).and_then(Json::as_arr).unwrap_or(&[]) }

/// `1:02:03` or `30:03`
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

/// "about 9 min" or "less than a minute"
fn about(seconds: f64) -> String { if seconds < 60.0 { "less than a minute".into() } else { format!("about {} min", (seconds / 60.0).round()) } }

/// For when the library folder is missing or not writable, so the transcript was kept elsewhere
fn tell_lost(lost: bool) { if lost { println!("Can’t find the library folder. New transcripts are being kept safe elsewhere."); } }

fn show(script: &Json) {
    println!("Title: {}\nChannel: {}", text(script, "title"), text(script, "channel"));
    if let Some(id) = script.str("videoId") { println!("Link: {}", url_of(id)); }
    println!("Length: {}\nTranscript file: {}", clock(number(script, "seconds")), text(script, "path"));
    tell_lost(flag(script, "unsaved"));
}

/// "33 MB" or "1.1 GB"
fn size(bytes: f64) -> String { if bytes < 1e9 { format!("{} MB", (bytes / 1e6).ceil()) } else { format!("{:.1} GB", bytes / 1e9) } }

/// What to ask the user before the download this video needs
fn question(id: &str, need: &Json) -> String {
    let (names, model, bytes) = (items(need, "names").iter().filter_map(Json::as_str).collect::<Vec<_>>().join(" and "), text(need, "model"), number(need, "size") - number(need, "got"));
    let what = if flag(need, "swap") && bytes <= 0.0 { format!("TinyASR can’t transcribe {names}, but {model}, which is already on this Mac, can.") }
        else if flag(need, "swap") { format!("TinyASR can’t transcribe {names}, but {model} can. It is a {} download.", size(bytes)) }
        else if names.is_empty() { format!("This video needs a model for {model} that isn’t on this Mac yet. It is a {} download.", size(bytes)) }
        else { format!("{names} {} spoken in this video. {model} needs its {names} model for that, which is a {} download.", if items(need, "names").len() > 1 { "are" } else { "is" }, size(bytes)) };
    format!("{what}\nNothing has been downloaded, and the video is waiting. Ask the user first. Only if they say yes, run: parrot download {}", url_of(id))
}

fn get(link: &str) -> Result<(), End> { show(&written(&mut Session::open()?, link)?); Ok(()) }

/// Returns the info of a finished transcript. For a new video, waits until transcription is done.
fn written(s: &mut Session, link: &str) -> Result<Json, End> {
    let found = s.call("video.check", obj([("url", link.into())]))?;
    let video = found.get("video").cloned().unwrap_or(Json::Null);
    if found.str("state") == Some("done") { return Ok(video); }
    // Without the library folder we can't tell whether the video is new
    wait(s, text(&video, "videoId"), if flag(&found, "lost") { "Can’t find the library folder, so this video is being transcribed from scratch" } else { "This is a new video, so it’s being transcribed" }, false)
}

fn again(id: &str, language: Option<&str>) -> Result<(), End> {
    let mut s = Session::open()?;
    s.call("script.redo", obj([("videoId", id.into()), ("language", language.map(str::to_string).into())]))?;
    show(&wait(&mut s, id, "Transcribing again", false)?);
    Ok(())
}

/// The user said yes to what `question` asked
fn download(id: &str) -> Result<(), End> {
    let mut s = Session::open()?;
    s.call("job.model", obj([("videoId", id.into())]))?;
    show(&wait(&mut s, id, "Transcribing", true)?);
    Ok(())
}

fn trash(id: &str) -> Result<(), End> {
    let answer = Session::open()?.call("script.trash", obj([("videoId", id.into())]))?;
    println!("Moved to the Trash: {}", text(&answer, "title"));
    Ok(())
}

/// Goes on only if this video needs no model, or one the user agreed to is on its way. Never downloads by itself.
/// `tried`: whether a download that failed is one we waited for. An older failure is no reason not to ask. `getting`: whether we said that it downloads
fn check_need(id: &str, job: &Json, tried: bool, getting: &mut bool) -> Result<(), End> {
    let Some(need) = job.get("need").filter(|n| **n != Json::Null) else { return Ok(()) };
    match need.str("state") {
        Some("downloading") => { if !std::mem::replace(getting, true) { eprintln!("Downloading the model ({}).", size(number(need, "size"))); } Ok(()) }
        Some("stopped") if tried => Err(Trouble::Refused(need.get("failure").cloned().unwrap_or(Json::Null)).into()),
        _ => Err(End::Ask(question(id, need))),
    }
}

/// Waits until the video in the queue is done, adding it if it isn't there. `what` is the first thing to print. `agreed`: whether the user just said yes to the download it needs
fn wait(s: &mut Session, id: &str, what: &str, agreed: bool) -> Result<Json, End> {
    let mut getting = false;
    let mut told = None;
    let mut said = false;
    // Say only once that YouTube refused and we are waiting to retry
    let mut tell_retrying = |j: &Json| if flag(j, "retrying") && !std::mem::replace(&mut said, true) { eprintln!("YouTube refused, so Parrot will try again shortly."); };
    // If the worker dies midway, wake it and carry on. Finished chunks are not repeated
    'again: for _ in 0..10 {
        // Start watching first so no event is missed.
        // Watching is per connection, so if a request loses the connection, start again from watching
        let asked = s.client.call("watch", Json::Null).and_then(|_| s.client.call("job.add", obj([("videoId", id.into())])));
        let answer = match asked { Err(Trouble::Lost(_)) => { s.client = Client::reconnect(&s.files, "ai")?; continue; } a => a? };
        let job = answer.get("video").unwrap_or(&Json::Null);
        if answer.str("state") == Some("done") { return Ok(job.clone()); }
        check_need(id, job, agreed, &mut getting)?;
        if told.is_none() {
            eprintln!("{what}. The video is {} long. Time needed: {}. Wait until this finishes.", clock(number(job, "duration")), about(number(job, "left")));
            told = Some(0);
        }
        tell_retrying(job);
        loop {
            let Ok(news) = s.client.news() else { s.client = Client::reconnect(&s.files, "ai")?; continue 'again };
            let data = news.get("data").unwrap_or(&Json::Null);
            if data.str("videoId") != Some(id) { continue; }
            tell_retrying(data);
            if news.str("news") == Some("job.changed") { check_need(id, data, true, &mut getting)?; }
            match news.str("news") {
                Some("job.done") => return Ok(data.clone()),
                Some("job.failed" | "job.changed") if matches!(data.str("state"), Some("failed" | "stopped")) => {
                    return Err(Trouble::Refused(data.get("failure").cloned().unwrap_or(Json::Null)).into());
                }
                Some("job.changed") if data.str("state") == Some("transcribing") => {
                    let (done, all) = (number(data, "progress"), number(data, "duration").max(1.0));
                    let tenth = (done / all * 10.0) as u32;
                    if tenth <= told.unwrap_or(0) { continue; }
                    told = Some(tenth);
                    eprintln!("{}% · {} of {} transcribed. Time left: {}.", tenth * 10, clock(done), clock(all), about(number(data, "left")));
                }
                _ => {}
            }
        }
    }
    Err(Trouble::Lost(std::io::Error::other("couldn’t finish after several tries")).into())
}

/// Prints two lines per transcript, plus whatever `more` adds below. Also prints how many were left out
fn show_all(answer: &Json, more: impl Fn(&Json)) {
    let scripts = items(answer, "scripts");
    for s in scripts {
        println!("{} · {} · {}\n  {}", text(s, "title"), text(s, "channel"), text(s, "written"), text(s, "path"));
        more(s);
    }
    let total = number(answer, "total") as usize;
    if total > scripts.len() { println!("{} more not shown.", total - scripts.len()); }
    tell_lost(flag(answer, "lost"));
}

fn list() -> Result<(), End> {
    let answer = Session::open()?.call("script.list", obj([("limit", 20.into())]))?;
    if items(&answer, "scripts").is_empty() { println!("The library is empty."); }
    show_all(&answer, |_| {});
    Ok(())
}

fn find(words: &str) -> Result<(), End> {
    let answer = Session::open()?.call("script.search", obj([("query", words.into()), ("limit", 20.into())]))?;
    if items(&answer, "scripts").is_empty() { println!("No videos mention “{words}”. Try another word."); }
    show_all(&answer, |s| {
        let hits = items(s, "hits");
        for h in hits { println!("  [{}] {}{}{}", clock(number(h, "at")), text(h, "before"), text(h, "word"), text(h, "after")); }
        let count = number(s, "count") as usize;
        if hits.len() == 5 && count > 5 { println!("  {count} matches in this video"); }
    });
    Ok(())
}

/// Turns the link into a video ID and runs the action. A link that isn't a YouTube video gets the same message as in `get`.
fn with(link: &str, act: impl FnOnce(&str) -> Result<(), End>) -> Result<(), End> {
    match video_id(link) { Ok(id) => act(&id), Err(_) => Session::open()?.call("video.check", obj([("url", link.into())])).map(|_| ()).map_err(End::from) }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["get", link] => get(link),
        ["find", ref words @ ..] if !words.concat().trim().is_empty() => find(&words.join(" ")),
        ["again", link] => with(link, |id| again(id, None)),
        ["again", link, "--language", code] | ["again", "--language", code, link] => {
            if !parrot_core::lang::is_known(code) { eprintln!("Unknown language. Use a code, such as en for English, ko for Korean or ja for Japanese."); return ExitCode::from(WRONG_USE); }
            with(link, |id| again(id, Some(code)))
        }
        ["download", link] => with(link, download),
        ["trash", link] => with(link, trash),
        ["list"] => list(),
        _ => { eprintln!("{HELP}"); return ExitCode::from(WRONG_USE); }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(End::Ask(question)) => { println!("{question}"); ExitCode::from(ASK_FIRST) }
        Err(End::Trouble(e)) => {
            eprintln!("{e}");
            ExitCode::from(if e.code() == "E-12" { NOT_READY } else { FAILED })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    /// One connection to a fake worker. Hangs up without answering when asked for `last`. Returns the names of the requests it got.
    fn serve(stream: UnixStream, last: Option<&str>) -> Vec<String> {
        let (mut out, mut asked) = (stream.try_clone().unwrap(), Vec::new());
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let ask = Json::parse(&line).unwrap();
            let method = ask.str("method").unwrap().to_string();
            asked.push(method.clone());
            if last == Some(&method) { break; }
            let video = obj([("videoId", "aaaaaaaaaaa".into()), ("title", "다 됐어요".into()), ("duration", 60.0.into())]);
            let state = if method == "job.add" { "queued" } else { "new" };
            writeln!(out, "{}", obj([("id", ask.num("id").into()), ("result", obj([("state", state.into()), ("video", video.clone())]))])).unwrap();
            // Like the real worker, send events only to a connection that asked to watch
            if method == "job.add" && asked.iter().any(|m| m == "watch") { writeln!(out, "{}", obj([("news", "job.done".into()), ("data", video)])).unwrap(); }
        }
        asked
    }

    #[test]
    fn keeps_waiting_even_if_the_worker_dies_at_any_moment() {
        for (n, last) in ["video.check", "watch", "job.add"].into_iter().enumerate() {
            let files = Files::open().unwrap();
            let files = Files::sandbox(files.data().parent().unwrap(), &format!("tool{n}")).unwrap();
            let path = parrot_core::client::socket(&files);
            files.create_dir(path.parent().unwrap()).unwrap();
            if path.exists() { files.remove_file(&path).unwrap(); }
            let listener = UnixListener::bind(&path).unwrap();
            let worker = std::thread::spawn(move || [Some(last), None].map(|last| serve(listener.accept().unwrap().0, last)));
            let (tell, told) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let client = Client::connect(&files, "ai").unwrap();
                let _ = tell.send(written(&mut Session { files, client }, "https://youtu.be/aaaaaaaaaaa").map(|v| v.str("title").map(str::to_string)).map_err(|e| format!("{e:?}")));
            });
            let answer = told.recv_timeout(std::time::Duration::from_secs(10)).unwrap_or_else(|_| panic!("{last}에서 끊기면 끝나지 않아요"));
            assert_eq!(answer, Ok(Some("다 됐어요".into())), "{last}");
            assert!(worker.join().unwrap()[1].ends_with(&["watch".into(), "job.add".into()]), "{last}");
        }
    }

    #[test]
    fn says_what_to_ask_before_a_download() {
        let need = |swap: bool, name: &str, model: &str, bytes: f64| obj([("swap", swap.into()), ("names", vec![Json::from(name)].into()), ("model", model.into()), ("size", bytes.into()), ("got", 0.0.into())]);
        let said = question("aaaaaaaaaaa", &need(false, "English", "TinyASR", 33_400_935.0));
        assert!(said.starts_with("English is spoken in this video. TinyASR needs its English model for that, which is a 34 MB download.\nNothing has been downloaded"), "{said}");
        assert!(question("aaaaaaaaaaa", &need(true, "Nepali", "Whisper large-v3", 0.0)).contains("already on this Mac"));
        // The command that downloads must not be among those Claude Code may run without asking
        let allowed = include_str!("../../core/src/skill.md").lines().find(|l| l.starts_with("allowed-tools:")).unwrap();
        assert!(!allowed.contains("download") && !allowed.contains("}}\" *"), "{allowed}");
    }

    #[test]
    fn an_old_failure_is_not_the_answer_to_a_new_request() {
        let failure = obj([("code", "E-06".into()), ("message", "No internet connection.".into())]);
        let job = obj([("need", obj([("state", "stopped".into()), ("model", "TinyASR".into()), ("names", vec![Json::from("English")].into()), ("size", 33_400_935.0.into()), ("got", 0.0.into()), ("failure", failure)]))]);
        assert!(matches!(check_need("aaaaaaaaaaa", &job, false, &mut false), Err(End::Ask(_))), "지난번에 실패했어도 다시 물어본다");
        assert!(matches!(check_need("aaaaaaaaaaa", &job, true, &mut false), Err(End::Trouble(t)) if t.code() == "E-06"), "방금 허락받은 것이 실패하면 까닭을 말한다");
    }
}
