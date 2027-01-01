//! Transcript files in the library: a title, a list of details, then paragraphs with timestamps.
use crate::text::Para;
use crate::youtube::Video;
use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};
use parrot_core::files::Files;
use parrot_core::lang;
use parrot_core::link::{url_of, video_id};

/// `03:12`, or `1:03:12` from one hour on
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

fn one_line(s: &str) -> String { s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ") }

pub fn render(v: &Video, language: &str, written: &str, paras: &[Para]) -> String {
    let mut out = format!("# {}\n\n", one_line(&v.title));
    for (name, value) in [("Channel", one_line(&v.channel)), ("Link", url_of(&v.id)), ("Length", clock(v.seconds)),
        ("Uploaded", v.uploaded.clone()), ("Transcribed", written.to_string()), ("Language", lang::name(language).to_string())] {
        let _ = writeln!(out, "- {name}: {value}");
    }
    for p in paras { let _ = write!(out, "\n[{}] {}\n", clock(p.at), one_line(&p.text)); }
    out
}

/// Top part of a transcript file. The user may have edited it, so missing values are left empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head { pub id: Option<String>, pub title: String, pub channel: String, pub seconds: f64, pub uploaded: String, pub written: String, pub language: String }

/// A transcript file read from the library
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script { pub head: Head, pub paras: Vec<Para> }

/// Splits a line that starts with `[12:03]` or `[1:02:03]` into time and text.
fn stamped(line: &str) -> Option<(f64, &str)> {
    let (time, text) = line.strip_prefix('[')?.split_once(']')?;
    Some((seconds_of(time)?, text.trim()))
}

fn seconds_of(clock: &str) -> Option<f64> {
    let (mut parts, mut sum) = (0, 0.0);
    for p in clock.split(':') {
        if !(1..=4).contains(&p.len()) || !p.bytes().all(|b| b.is_ascii_digit()) { return None; }
        sum = sum * 60.0 + p.parse::<f64>().unwrap_or(0.0);
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(sum)
}

/// The head is read only up to the first paragraph. Every line after that is text.
pub fn parse(text: &str) -> Script {
    let (mut s, mut paras) = (Head::default(), Vec::<Para>::new());
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some((at, text)) = stamped(line) { paras.push(Para { at, text: text.to_string() }); continue; }
        // If the user split a line, join it to the paragraph before
        if let Some(last) = paras.last_mut() { last.text.push('\n'); last.text.push_str(line); continue; }
        if let Some(title) = line.strip_prefix("# ") { if s.title.is_empty() { s.title = title.trim().to_string(); } continue; }
        let Some((name, value)) = line.strip_prefix("- ").and_then(|l| l.split_once(':')) else { continue };
        let value = value.trim();
        // Transcripts made before Parrot spoke English have Korean names
        match name.trim() {
            "Channel" | "채널" => s.channel = value.into(),
            "Link" | "링크" => s.id = video_id(value).ok(),
            "Length" | "영상 길이" => s.seconds = seconds_of(value).unwrap_or(0.0),
            "Uploaded" | "올라온 날" => s.uploaded = value.into(),
            "Transcribed" | "받아쓴 날" => s.written = value.into(),
            "Language" | "언어" => s.language = value.into(),
            _ => {}
        }
    }
    Script { head: s, paras }
}

/// A file without a title uses its file name.
fn named(mut head: Head, path: &Path) -> Head {
    if head.title.is_empty() { head.title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned(); }
    head
}

pub fn read(path: &Path) -> io::Result<Script> {
    let s = parse(&String::from_utf8_lossy(&std::fs::read(path)?));
    Ok(Script { head: named(s.head, path), paras: s.paras })
}

/// Whether the file exists but can't be read: no permission, empty, or so garbled that no paragraph comes out.
/// If only part of it is garbled, showing the rest is better.
pub fn is_broken(path: &Path) -> bool {
    match std::fs::read(path) {
        Err(e) => e.kind() != io::ErrorKind::NotFound,
        Ok(bytes) => bytes.is_empty() || std::str::from_utf8(&bytes).is_err() && parse(&String::from_utf8_lossy(&bytes)).paras.is_empty(),
    }
}

/// Reads only the head and whether the file has any text. Stops at the first paragraph, so only the start of a long file is read.
/// The head is the same as the one `read` returns.
pub fn read_head(path: &Path) -> io::Result<(Head, bool)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let (mut bytes, mut more) = (Vec::new(), 4096);
    loop {
        let ended = file.by_ref().take(more).read_to_end(&mut bytes)? < more as usize;
        // Even if the read stops mid-file, the head is complete once a paragraph has appeared
        let s = parse(&String::from_utf8_lossy(&bytes));
        if ended || !s.paras.is_empty() { return Ok((named(s.head, path), !s.paras.is_empty())); }
        more *= 4;
    }
}

/// File name made from the title. Path separators and line breaks become spaces, and it is cut at 80 characters.
fn stem(title: &str) -> String {
    let plain = one_line(&title.replace(['/', ':'], " "));
    // Finder hides names that start with a dot
    let short: String = plain.trim_start_matches(['.', ' ']).chars().take(80).collect();
    let mut short = short.trim_end();
    // macOS allows names up to 255 bytes in UTF-8. Leave room for the video ID and the extension
    while short.len() > 255 - " (12345678901).md".len() { short = &short[..short.char_indices().last().map_or(0, |(i, _)| i)]; }
    short.to_string()
}

/// Changes only the title line and keeps the user's other edits. `None` if the title has no usable characters
pub fn retitle(text: &str, title: &str) -> Option<(String, String)> {
    let title: String = one_line(title).chars().take(200).collect();
    let title = title.trim_end().to_string();
    if title.is_empty() { return None; }
    let mark = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let mut at = mark;
    for line in text[mark..].split_inclusive('\n') {
        if stamped(line.trim()).is_some() { break; }
        if line.trim().strip_prefix("# ").is_some_and(|t| !t.trim().is_empty()) {
            let end = at + line.trim_end_matches(['\r', '\n']).len();
            return Some((format!("{}# {title}{}", &text[..at], &text[end..]), title));
        }
        at += line.len();
    }
    Some((format!("{}# {title}\n\n{}", &text[..mark], &text[mark..]), title))
}

/// New path for a transcript whose title changed. Never a path that another file already has.
pub fn place_for(old: &Path, title: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let me = old.symlink_metadata()?;
    let stem = stem(title);
    // If no character can be used in a file name, keep the current name
    if stem.is_empty() { return Ok(old.to_path_buf()); }
    let free = |p: &PathBuf| match p.symlink_metadata() { Ok(m) => (m.dev(), m.ino()) == (me.dev(), me.ino()), Err(e) => e.kind() == io::ErrorKind::NotFound };
    (1..1000).map(|n| old.with_file_name(if n == 1 { format!("{stem}.md") } else { format!("{stem} {n}.md") })).find(free).ok_or_else(|| io::ErrorKind::AlreadyExists.into())
}

/// Where this video's transcript goes. If another video has the same name, the video ID is added.
pub fn place(folder: &Path, v: &Video) -> io::Result<PathBuf> {
    let stem = stem(&v.title);
    let id = &v.id;
    let names = [if stem.is_empty() { id.clone() } else { stem.clone() }, format!("{stem} ({id})").trim().to_string()];
    for name in names {
        let path = folder.join(format!("{name}.md"));
        match read_head(&path).map(|(head, _)| head.id) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
            Ok(Some(found)) if found == *id => return Ok(path),
            _ => {}
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("another file has the same name: {stem}")))
}

/// Swaps the file in once it is fully written. The old transcript goes to the Trash, so the user's edits are never lost.
/// `old` is where this video's transcript is now. If the user renamed it, that name is kept.
pub fn save(files: &Files, folder: &Path, v: &Video, text: &str, old: Option<&Path>) -> io::Result<PathBuf> {
    let path = match old.filter(|p| p.parent() == Some(folder)) { Some(p) => p.to_path_buf(), None => place(folder, v)? };
    let fresh = folder.join(format!(".{}.new", v.id));
    files.write(&fresh, text.as_bytes())?;
    if path.symlink_metadata().is_ok() {
        if let Err(e) = files.trash(&path) { let _ = files.remove_file(&fresh); return Err(e); }
    }
    files.rename(&fresh, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, title: &str) -> Video { Video { id: id.into(), title: title.into(), channel: "채널\n이름".into(), seconds: 1803.4, uploaded: "2016-06-08".into() } }

    #[test]
    fn looks_like_the_document() {
        let text = render(&v("UWq0icuSTnw", "뇌의 미래와\n인공 자아"), "ko", "2026-12-27", &[Para { at: 17.9, text: "제가 준비한".into() }, Para { at: 3725.0, text: "(말 없음)".into() }]);
        assert_eq!(text, "# 뇌의 미래와 인공 자아\n\n- Channel: 채널 이름\n- Link: https://www.youtube.com/watch?v=UWq0icuSTnw\n- Length: 30:03\n- Uploaded: 2016-06-08\n- Transcribed: 2026-12-27\n- Language: Korean\n\n[00:17] 제가 준비한\n\n[1:02:05] (말 없음)\n");
    }

    #[test]
    fn reads_back_what_it_wrote_and_what_people_changed() {
        let paras = vec![Para { at: 17.0, text: "제가 [준비한] 내용".into() }, Para { at: 3725.0, text: "(말 없음)".into() }];
        let s = parse(&render(&v("UWq0icuSTnw", "[특강] 뇌: 미래"), "ko", "2026-12-27", &paras));
        assert_eq!(s, Script { head: Head { id: Some("UWq0icuSTnw".into()), title: "[특강] 뇌: 미래".into(), channel: "채널 이름".into(), seconds: 1803.0, uploaded: "2016-06-08".into(), written: "2026-12-27".into(), language: "Korean".into() }, paras });
        let s = parse("\u{feff}[00:05] 첫 줄\r\n이어진 줄\r\n\r\n[99:99:99] 끝\n[1:2:3:4] 시간이 아님\n- 링크: 뒤에 나온 것");
        assert_eq!((s.head.id, s.paras.len(), s.paras[0].text.as_str()), (None, 2, "첫 줄\n이어진 줄"));
        for odd in ["", "#", "- 링크", "- 링크: 이상함", "[", "[:]", "[1:]", "[99999999999999999999:1] x", "\u{0}"] { assert!(parse(odd).paras.is_empty(), "{odd:?}"); }
    }

    /// Reading only the head gives the same head as reading the whole file. Reads grow from 4 KB, so the files here cross that boundary.
    #[test]
    fn the_head_alone_reads_the_same_as_the_whole() {
        std::env::set_var("YTS_SANDBOX", "script-names");
        let files = Files::open().unwrap();
        let path = files.data().join("head.md");
        let link = "- 링크: https://www.youtube.com/watch?v=UWq0icuSTnw\n";
        let long = "가".repeat(5000);
        for (text, talks) in [
            (format!("# 제목\n{link}\n[00:01] 말\n"), true),
            // The head is longer than 4 KB and the first paragraph comes after it
            (format!("# 제목\n- 메모: {long}\n- 채널: 뒤에 있는 채널\n{link}\n[00:09] 말\n"), true),
            (format!("그냥 메모 {long}\n- 채널: 메모 채널\n"), false),
            (String::new(), false),
        ] {
            files.write(&path, text.as_bytes()).unwrap();
            let whole = read(&path).unwrap();
            assert_eq!(read_head(&path).unwrap(), (whole.head, talks), "{}", text.chars().take(20).collect::<String>());
            assert_eq!(!whole.paras.is_empty(), talks);
        }
    }

    #[test]
    fn names_are_safe_and_never_clash() {
        std::env::set_var("YTS_SANDBOX", "script-names");
        let files = Files::open().unwrap();
        for f in std::fs::read_dir(files.library()).unwrap() { files.remove_file(&f.unwrap().path()).unwrap(); }
        let put = |v: &Video, text: &str| save(&files, &files.library(), v, &format!("{text}{}", render(v, "ko", "2026-12-27", &[])), None).unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(put(&v("aaaaaaaaaaa", "강연"), ""), "강연.md");
        assert_eq!(put(&v("bbbbbbbbbbb", "강연"), ""), "강연 (bbbbbbbbbbb).md");
        assert_eq!(put(&v("aaaaaaaaaaa", "강연"), ""), "강연.md", "같은 영상은 같은 자리다");
        assert_eq!(put(&v("ccccccccccc", "../a/b:c\n d"), ""), "a b c d.md");
        assert_eq!(put(&v("ddddddddddd", " / "), ""), "ddddddddddd.md");
        assert_eq!(put(&v("eeeeeeeeeee", "Lecture"), ""), "Lecture.md");
        assert_eq!(put(&v("fffffffffff", "LECTURE"), ""), "LECTURE (fffffffffff).md", "맥은 대소문자를 같은 이름으로 본다");
        // Titles of 80 Hangul characters plus a video ID, or made only of emoji, can still be saved
        for (i, long) in ["가".repeat(200), "🧠".repeat(200), "👨‍👩‍👧‍👦".repeat(50)].iter().enumerate() {
            for c in ['1', '2'] { assert!(put(&v(&format!("{i}{}", c.to_string().repeat(10)), long), "").ends_with(".md")); }
        }
        // Saving the same video again leaves the old transcript in the Trash. A name the user chose is kept
        let old = files.library().join("내가 바꾼 이름.md");
        files.write(&old, "사용자가 고친 글".as_bytes()).unwrap();
        let trash = files.data().parent().unwrap().join("trash");
        let kept = || std::fs::read_dir(&trash).into_iter().flatten().filter(|e| std::fs::read_to_string(e.as_ref().unwrap().path()).is_ok_and(|t| t == "사용자가 고친 글")).count();
        let before = kept();
        assert_eq!(save(&files, &files.library(), &v("aaaaaaaaaaa", "강연"), "새 글", Some(&old)).unwrap(), old);
        assert_eq!((std::fs::read_to_string(&old).unwrap().as_str(), kept()), ("새 글", before + 1));
        // A file the user put there is not overwritten
        files.write(&files.library().join("메모.md"), "내 메모".as_bytes()).unwrap();
        assert_eq!(put(&v("ggggggggggg", "메모"), ""), "메모 (ggggggggggg).md");
    }

    #[test]
    fn reads_transcripts_with_korean_details() {
        let old = "# 강연\n\n- 채널: 채널 이름\n- 링크: https://www.youtube.com/watch?v=UWq0icuSTnw\n- 영상 길이: 30:03\n- 올라온 날: 2016-06-08\n- 받아쓴 날: 2026-12-27\n- 언어: 한국어\n\n[00:17] 말\n";
        let new = "# 강연\n\n- Channel: 채널 이름\n- Link: https://www.youtube.com/watch?v=UWq0icuSTnw\n- Length: 30:03\n- Uploaded: 2016-06-08\n- Transcribed: 2026-12-27\n- Language: 한국어\n\n[00:17] 말\n";
        let s = parse(old);
        assert_eq!((s.head.seconds, s.head.channel.as_str()), (1803.0, "채널 이름"));
        assert_eq!(s, parse(new));
    }
}
