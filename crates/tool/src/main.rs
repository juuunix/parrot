//! Command line tool for AI agents. Results go to stdout, progress to stderr.
use std::process::ExitCode;
use parrot_core::client::{Client, Trouble};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::link::{url_of, video_id};

const HELP: &str = "쓰는 법:
  parrot get <유튜브 링크>   스크립트 파일 자리를 알려 준다. 처음 보는 영상이면 다 받아쓸 때까지 기다린다
  parrot find <말>           보관함에서 제목, 채널 이름, 영상에서 한 말로 찾는다
  parrot again <유튜브 링크> [--language ko]
                             이미 받아쓴 영상을 다시 받아쓴다. 예전 글은 휴지통으로 간다
  parrot trash <유튜브 링크> 스크립트를 휴지통으로 보낸다
  parrot list                최근에 받아쓴 영상 20개를 보여준다";

/// Exit codes
const FAILED: u8 = 1;
const WRONG_USE: u8 = 2;
const NOT_READY: u8 = 3;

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

/// "takes about 9 minutes" or "takes less than a minute". `verb` is the Korean for "takes" or "left"
fn about(seconds: f64, verb: &str) -> String { if seconds < 60.0 { format!("1분도 안 {verb}") } else { format!("{}분쯤 {verb}", (seconds / 60.0).round()) } }

/// For when the library folder is missing or not writable, so the transcript was kept elsewhere
fn tell_lost(lost: bool) { if lost { println!("보관함 폴더를 찾을 수 없어요. 받아쓴 글은 따로 보관해 뒀어요."); } }

fn show(script: &Json) {
    println!("제목: {}\n채널: {}", text(script, "title"), text(script, "channel"));
    if let Some(id) = script.str("videoId") { println!("링크: {}", url_of(id)); }
    println!("영상 길이: {}\n스크립트 파일: {}", clock(number(script, "seconds")), text(script, "path"));
    tell_lost(flag(script, "unsaved"));
}

fn get(link: &str) -> Result<(), Trouble> { show(&written(&mut Session::open()?, link)?); Ok(()) }

/// Returns the info of a finished transcript. For a new video, waits until transcription is done.
fn written(s: &mut Session, link: &str) -> Result<Json, Trouble> {
    let found = s.call("video.check", obj([("url", link.into())]))?;
    let video = found.get("video").cloned().unwrap_or(Json::Null);
    if found.str("state") == Some("done") { return Ok(video); }
    // Without the library folder we can't tell whether the video is new
    wait(s, text(&video, "videoId"), if flag(&found, "lost") { "보관함 폴더를 찾을 수 없어서 새로 받아쓰고 있어요" } else { "처음 보는 영상이라 받아쓰고 있어요" })
}

fn again(id: &str, language: Option<&str>) -> Result<(), Trouble> {
    let mut s = Session::open()?;
    s.call("script.redo", obj([("videoId", id.into()), ("language", language.map(str::to_string).into())]))?;
    show(&wait(&mut s, id, "다시 받아쓰고 있어요")?);
    Ok(())
}

fn trash(id: &str) -> Result<(), Trouble> {
    let answer = Session::open()?.call("script.trash", obj([("videoId", id.into())]))?;
    println!("휴지통으로 보냈어요: {}", text(&answer, "title"));
    Ok(())
}

/// Waits until the video in the queue is done, adding it if it isn't there. `what` is the first thing to print.
fn wait(s: &mut Session, id: &str, what: &str) -> Result<Json, Trouble> {
    let mut told = None;
    let mut said = false;
    // Say only once that YouTube refused and we are waiting to retry
    let mut tell_retrying = |j: &Json| if flag(j, "retrying") && !std::mem::replace(&mut said, true) { eprintln!("유튜브가 거절해서 잠시 뒤에 다시 해요."); };
    // If the worker dies midway, wake it and carry on. Finished chunks are not repeated
    'again: for _ in 0..10 {
        // Start watching first so no event is missed.
        // Watching is per connection, so if a request loses the connection, start again from watching
        let asked = s.client.call("watch", Json::Null).and_then(|_| s.client.call("job.add", obj([("videoId", id.into())])));
        let answer = match asked { Err(Trouble::Lost(_)) => { s.client = Client::reconnect(&s.files, "ai")?; continue; } a => a? };
        let job = answer.get("video").unwrap_or(&Json::Null);
        if answer.str("state") == Some("done") { return Ok(job.clone()); }
        if told.is_none() {
            eprintln!("{what}. {}짜리라 {}. 다 될 때까지 기다려 주세요.", clock(number(job, "duration")), about(number(job, "left"), "걸려요"));
            told = Some(0);
        }
        tell_retrying(job);
        loop {
            let Ok(news) = s.client.news() else { s.client = Client::reconnect(&s.files, "ai")?; continue 'again };
            let data = news.get("data").unwrap_or(&Json::Null);
            if data.str("videoId") != Some(id) { continue; }
            tell_retrying(data);
            match news.str("news") {
                Some("job.done") => return Ok(data.clone()),
                Some("job.failed" | "job.changed") if matches!(data.str("state"), Some("failed" | "stopped")) => {
                    return Err(Trouble::Refused(data.get("failure").cloned().unwrap_or(Json::Null)));
                }
                Some("job.changed") if data.str("state") == Some("transcribing") => {
                    let (done, all) = (number(data, "progress"), number(data, "duration").max(1.0));
                    let tenth = (done / all * 10.0) as u32;
                    if tenth <= told.unwrap_or(0) { continue; }
                    told = Some(tenth);
                    eprintln!("{}% · {} 중 {}까지 받아썼어요. {}.", tenth * 10, clock(all), clock(done), about(number(data, "left"), "남았어요"));
                }
                _ => {}
            }
        }
    }
    Err(Trouble::Lost(std::io::Error::other("여러 번 다시 해도 끝내지 못했어요")))
}

/// Prints two lines per transcript, plus whatever `more` adds below. Also prints how many were left out
fn show_all(answer: &Json, more: impl Fn(&Json)) {
    let scripts = items(answer, "scripts");
    for s in scripts {
        println!("{} · {} · {}\n  {}", text(s, "title"), text(s, "channel"), text(s, "written"), text(s, "path"));
        more(s);
    }
    let total = number(answer, "total") as usize;
    if total > scripts.len() { println!("이 밖에 {}개가 더 있어요.", total - scripts.len()); }
    tell_lost(flag(answer, "lost"));
}

fn list() -> Result<(), Trouble> {
    let answer = Session::open()?.call("script.list", obj([("limit", 20.into())]))?;
    if items(&answer, "scripts").is_empty() { println!("보관함이 비어 있어요."); }
    show_all(&answer, |_| {});
    Ok(())
}

/// Korean subject particle: one form after a final consonant, another after a vowel, and both when the word doesn't end in Hangul
fn subject(word: &str) -> &'static str {
    match word.chars().last().map(|c| c as u32) { Some(n @ 0xAC00..=0xD7A3) => if (n - 0xAC00) % 28 > 0 { "이" } else { "가" }, _ => "이(가)" }
}

fn find(words: &str) -> Result<(), Trouble> {
    let answer = Session::open()?.call("script.search", obj([("query", words.into()), ("limit", 20.into())]))?;
    if items(&answer, "scripts").is_empty() { println!("“{words}”{} 나오는 영상이 없어요. 다른 말로 찾아보세요.", subject(words)); }
    show_all(&answer, |s| {
        let hits = items(s, "hits");
        for h in hits { println!("  [{}] {}{}{}", clock(number(h, "at")), text(h, "before"), text(h, "word"), text(h, "after")); }
        let count = number(s, "count") as usize;
        if hits.len() == 5 && count > 5 { println!("  이 영상에 모두 {count}번 나온다"); }
    });
    Ok(())
}

/// Turns the link into a video ID and runs the action. A link that isn't a YouTube video gets the same message as in `get`.
fn with(link: &str, act: impl FnOnce(&str) -> Result<(), Trouble>) -> Result<(), Trouble> {
    match video_id(link) { Ok(id) => act(&id), Err(_) => Session::open()?.call("video.check", obj([("url", link.into())])).map(|_| ()) }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["get", link] => get(link),
        ["find", ref words @ ..] if !words.concat().trim().is_empty() => find(&words.join(" ")),
        ["again", link] => with(link, |id| again(id, None)),
        ["again", link, "--language", code] | ["again", "--language", code, link] => {
            if !parrot_core::lang::is_known(code) { eprintln!("모르는 언어예요. 한국어는 ko, 영어는 en, 일본어는 ja처럼 적어 주세요."); return ExitCode::from(WRONG_USE); }
            with(link, |id| again(id, Some(code)))
        }
        ["trash", link] => with(link, trash),
        ["list"] => list(),
        _ => { eprintln!("{HELP}"); return ExitCode::from(WRONG_USE); }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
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
                let _ = tell.send(written(&mut Session { files, client }, "https://youtu.be/aaaaaaaaaaa").map(|v| v.str("title").map(str::to_string)).map_err(|e| e.to_string()));
            });
            let answer = told.recv_timeout(std::time::Duration::from_secs(10)).unwrap_or_else(|_| panic!("{last}에서 끊기면 끝나지 않아요"));
            assert_eq!(answer, Ok(Some("다 됐어요".into())), "{last}");
            assert!(worker.join().unwrap()[1].ends_with(&["watch".into(), "job.add".into()]), "{last}");
        }
    }
}
