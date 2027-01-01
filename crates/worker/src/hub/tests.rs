//! Tests for the queue, the library and transcription. They run no real transcription and send nothing to YouTube.
use super::*;
use crate::setup;
use crate::spoken::Run;
use parrot_core::model::{pack_for, LID, MODEL, MODEL_NAME, PACKS, TOOL, VAD};
use crate::work::redo_mark;
use std::path::Path;
use std::sync::mpsc::channel;

fn hub(name: &str) -> Hub {
    let files = Files::open().unwrap();
    let files = Files::sandbox(files.data().parent().unwrap(), name).unwrap();
    files.create_dir(&files.library()).unwrap();
    for dir in [files.data().join("jobs"), files.library().to_path_buf()] {
        for f in std::fs::read_dir(dir).into_iter().flatten() { let p = f.unwrap().path(); if p.is_file() { files.remove_file(&p).unwrap(); } }
    }
    // Start with Whisper only, whatever an earlier run left
    for (m, _) in PACKS.iter().map(|p| p.file) { let _ = files.remove_file(&files.data().join(m)); }
    let _ = files.remove_file(&files.data().join("model.json"));
    // Pretend the model is there by matching only the sizes. Nothing is really transcribed
    files.create_dir(&files.data().join("models")).unwrap();
    for (m, item) in [MODEL, VAD, LID] { files.append(&files.data().join(m)).unwrap().set_len(item.size).unwrap(); }
    files.create_dir(&files.data().join("tools")).unwrap();
    files.write(&files.data().join(TOOL.0), b"#!/bin/sh\nexit 1\n").unwrap();
    files.make_executable(&files.data().join(TOOL.0)).unwrap();
    Hub::new(files.clone(), Log::new(files)).unwrap()
}

fn ask(h: &Hub, who: u64, id: &str) -> Json {
    let video = Video { id: id.into(), title: id.into(), channel: String::new(), seconds: 100.0, uploaded: String::new() };
    h.lock().checked.insert(id.into(), video);
    h.call(who, "job.add", &obj([("videoId", id.into())])).unwrap()
}

fn line(h: &Hub) -> String { h.lock().jobs.iter().map(|j| j.video.id[..1].to_string()).collect() }

const APP: u64 = 1;
const AI: u64 = 2;

fn both(h: &Hub) {
    for (n, app) in [(APP, true), (AI, false)] { h.join(n, app, &parrot_core::client::version(), channel().0).unwrap(); }
}

#[test]
fn nothing_is_queued_before_the_model_is_ready() {
    let h = hub("hub-no-model");
    both(&h);
    let (name, item) = MODEL;
    let model = h.files.data().join(name);
    h.files.append(&model).unwrap().set_len(item.size - 1).unwrap();
    for who in [From::App, From::Ai] { assert!(h.enqueue("aaaaaaaaaaa", who, None, None, false, &Stop::default()).is_err()); }
    assert!(h.lock().jobs.is_empty());
    h.files.append(&model).unwrap().set_len(item.size).unwrap();
    ask(&h, APP, "aaaaaaaaaaa");
    assert_eq!(h.lock().jobs.len(), 1);
}

#[test]
fn ai_goes_right_after_the_running_one_in_the_order_it_asked() {
    let h = hub("hub-order");
    both(&h);
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"] { ask(&h, APP, id); }
    assert_eq!(h.next().unwrap().0.video.id, "aaaaaaaaaaa");
    ask(&h, AI, "xxxxxxxxxxx");
    ask(&h, AI, "yyyyyyyyyyy");
    assert_eq!(line(&h), "axybc");
    ask(&h, AI, "ccccccccccc"); // queued by the app, asked for again by the AI
    ask(&h, AI, "xxxxxxxxxxx"); // already in the AI's turn
    ask(&h, AI, "aaaaaaaaaaa"); // the current one
    ask(&h, APP, "yyyyyyyyyyy");
    assert_eq!(line(&h), "axycb");
    // Same order after a restart
    let again = Hub::new(h.files.clone(), h.log.clone()).unwrap();
    assert_eq!(line(&again), "axycb");
}

#[test]
fn failed_work_is_tried_again_and_finished_work_is_not() {
    let h = hub("hub-again");
    both(&h);
    ask(&h, APP, "aaaaaaaaaaa");
    ask(&h, APP, "bbbbbbbbbbb");
    let (job, _) = h.next().unwrap();
    h.finish(&job, fail(Why::Crashed, "시험"));
    assert_eq!(h.lock().jobs[0].state, State::Failed);
    assert_eq!(h.next().unwrap().0.video.id, "bbbbbbbbbbb", "실패한 것은 건너뛴다");
    assert_eq!(ask(&h, APP, "aaaaaaaaaaa").get("video").unwrap().str("state"), Some("waiting"));
    assert_eq!(line(&h), "ba");

    h.files.write(&h.files.library().join("다 된 것.md"), "# 제목\n\n- 링크: https://www.youtube.com/watch?v=ddddddddddd\n\n[00:01] 말\n".as_bytes()).unwrap();
    assert_eq!(ask(&h, AI, "ddddddddddd").str("state"), Some("done"));
    assert_eq!(line(&h), "ba");
}

fn put(h: &Hub, name: &str, id: &str, text: &str) -> PathBuf {
    let path = h.files.library().join(name);
    h.files.write(&path, format!("# 제목\n\n- 채널: 채널\n- 링크: https://www.youtube.com/watch?v={id}\n- 영상 길이: 01:00\n\n[00:01] {text}\n").as_bytes()).unwrap();
    path
}

#[test]
fn trashed_script_comes_back_with_the_same_name_and_text() {
    let h = hub("hub-trash");
    both(&h);
    let path = put(&h, "내가 고친 이름.md", "aaaaaaaaaaa", "사용자가 고친 말");
    let before = std::fs::read(&path).unwrap();
    let undo = h.call(APP, "script.trash", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap().num("undo").unwrap();
    assert!(!path.exists());
    let back = |who| h.call(who, "script.restore", &obj([("undo", undo.into())]));
    assert!(matches!(back(AI), Err(Fail::Because(Why::AppOnly, _))), "되돌리기는 앱에서만 한다");
    // Don't overwrite a file that took the same name meanwhile
    h.files.write(&path, b"other").unwrap();
    assert!(back(APP).is_err() && std::fs::read(&path).unwrap() == b"other");
    h.files.remove_file(&path).unwrap();
    back(APP).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(back(APP).is_err(), "두 번 되돌리지 않는다");
    for bad in ["zzzzzzzzzzz", "../x", ""] { assert!(h.call(APP, "script.trash", &obj([("videoId", bad.into())])).is_err()); }
    for bad in ["/etc/hosts".to_string(), h.files.data().join("jobs").display().to_string()] { assert!(h.call(APP, "script.trash", &obj([("path", bad.into())])).is_err()); }
}

#[test]
fn renaming_changes_the_title_and_the_file_and_nothing_else() {
    let h = hub("hub-rename");
    both(&h);
    let path = put(&h, "예전.md", "aaaaaaaaaaa", "내가 고친 말");
    let other = put(&h, "겹치는 이름.md", "bbbbbbbbbbb", "다른 글");
    let (before, others) = (std::fs::read_to_string(&path).unwrap(), std::fs::read(&other).unwrap());
    let when = std::fs::metadata(&path).unwrap().modified().unwrap();
    let name = |who, t: &str| h.call(who, "script.rename", &obj([("videoId", "aaaaaaaaaaa".into()), ("title", t.into())]));
    assert!(matches!(name(AI, "새 이름"), Err(Fail::Because(Why::AppOnly, _))));
    for bad in ["", "  \n "] { assert!(name(APP, bad).is_err()); }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    let done = name(APP, " 회의: 1/2\n정리 ").unwrap();
    let to = h.files.library().join("회의 1 2 정리.md");
    assert_eq!((done.str("title"), done.str("path")), (Some("회의: 1/2 정리"), to.to_str()));
    assert!(!path.exists());
    assert_eq!(std::fs::read_to_string(&to).unwrap(), before.replace("# 제목", "# 회의: 1/2 정리"));
    assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), when + Duration::from_millis(1));
    assert_eq!(h.lock().library.find("aaaaaaaaaaa").unwrap().script.title, "회의: 1/2 정리");

    // If another transcript has the name, leave it alone and add a number. Renaming to the same title again doesn't raise the number
    for _ in 0..2 { assert!(name(APP, "겹치는 이름").unwrap().str("path").unwrap().ends_with("겹치는 이름 2.md")); }
    assert_eq!(std::fs::read(&other).unwrap(), others);
    name(APP, "../../밖").unwrap();
    assert_eq!(std::fs::read_dir(h.files.library()).unwrap().count(), 2, "보관함 밖으로 나가지 않는다");
    let redo = |m: &str| h.call(APP, "script.redo", &obj([("videoId", "aaaaaaaaaaa".into()), ("model", m.into())]));
    assert!(redo("없는 모델").is_err());
    redo(MODEL_NAME).unwrap();
    assert_eq!(h.lock().jobs[0].video.title, "../../밖", "다시 추출해도 바꾼 제목을 쓴다");
}

#[test]
fn redo_keeps_the_old_script_until_the_new_one_is_done() {
    let h = hub("hub-redo");
    both(&h);
    let path = put(&h, "예전.md", "aaaaaaaaaaa", "예전 말");
    let redo = |l: Option<&str>| h.call(APP, "script.redo", &obj([("videoId", "aaaaaaaaaaa".into()), ("language", l.map(str::to_string).into())]));
    assert!(redo(Some("없는말")).is_err());
    let job = redo(Some("en")).unwrap();
    assert_eq!((job.str("state"), job.get("video").unwrap().str("language")), (Some("queued"), Some("en")));
    let (job, _) = h.next().unwrap();
    assert!(job.redo && path.exists());
    // The old one survives a failure. A redo in another language uses that language
    h.finish(&job, fail(Why::Crashed, "시험"));
    assert!(path.exists());
    redo(Some("ja")).unwrap();
    assert_eq!(h.next().unwrap().0.language.as_deref(), Some("ja"));
    h.call(APP, "job.stop", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert!(path.exists() && h.lock().jobs.is_empty(), "그만둬도 예전 것은 그대로다");
    assert!(h.call(APP, "script.redo", &obj([("videoId", "zzzzzzzzzzz".into())])).is_err(), "보관함에 없으면 다시 받아쓸 것도 없다");
}

#[test]
fn moving_the_library_never_loses_a_script() {
    use std::os::unix::fs::PermissionsExt;
    let h = hub("hub-move-library");
    let first = h.files.data().parent().unwrap().join("library");
    // Undo what an earlier run changed
    let _ = h.files.remove_file(&h.files.data().join("library.json"));
    let h = Hub::new(Files::sandbox(h.files.data().parent().unwrap().parent().unwrap().parent().unwrap(), "hub-move-library").unwrap(), h.log.clone()).unwrap();
    let next = h.files.create_dir(&first.with_file_name("새 폴더")).unwrap();
    for dir in [&first, &next] { for f in std::fs::read_dir(dir).unwrap() { h.files.remove_file(&f.unwrap().path()).unwrap(); } }
    both(&h);
    put(&h, "글.md", "aaaaaaaaaaa", "하나");
    put(&h, "같은 영상.md", "aaaaaaaaaaa", "둘");
    put(&h, "다른 글.md", "bbbbbbbbbbb", "셋");
    let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    h.files.append(&first.join("다른 글.md")).unwrap().set_modified(long_ago).unwrap();
    h.files.write(&next.join("글.md"), b"already here").unwrap();
    let undo = h.call(APP, "script.trash", &obj([("path", first.join("같은 영상.md").display().to_string().into())])).unwrap().num("undo").unwrap();
    let names = |d: &Path| { let mut n: Vec<String> = std::fs::read_dir(d).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect(); n.sort(); n };
    let set = |to: &Path, take: bool| h.call(APP, "library.set", &obj([("path", to.display().to_string().into()), ("move", take.into())]));

    // Refuse folders that are read-only, missing, used by the app or not allowed, and change nothing
    std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o555)).unwrap();
    for bad in [next.clone(), first.join("없는 곳"), h.files.data().to_path_buf(), first.parent().unwrap().to_path_buf(), PathBuf::from("/usr"), PathBuf::new()] {
        assert!(matches!(set(&bad, true), Err(Fail::Because(Why::BadFolder, _))), "{}", bad.display());
    }
    std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!((h.files.library(), names(&first)), (first.clone(), vec!["글.md".to_string(), "다른 글.md".into()]));
    assert!(matches!(h.call(AI, "library.set", &Json::Null), Err(Fail::Because(Why::AppOnly, _))));

    assert_eq!(set(&next, true).unwrap().num("moved"), Some(2.0));
    assert_eq!(names(&next), ["글 2.md", "글.md", "다른 글.md"], "있던 파일은 덮어쓰지 않는다");
    assert_eq!((std::fs::read(next.join("글.md")).unwrap(), names(&first).len()), (b"already here".to_vec(), 0));
    assert_eq!(std::fs::metadata(next.join("다른 글.md")).unwrap().modified().unwrap(), long_ago);
    // Quitting midway may leave an identical copy. Don't make a second one
    h.files.write(&first.join("다른 글.md"), &std::fs::read(next.join("다른 글.md")).unwrap()).unwrap();
    assert_eq!(set(&first, false).unwrap().num("moved"), Some(0.0));
    assert_eq!(set(&next, true).unwrap().num("moved"), Some(1.0));
    assert_eq!((names(&next), names(&first).len()), (vec!["글 2.md".to_string(), "글.md".into(), "다른 글.md".into()], 0));
    // Report how many couldn't be removed from the old folder
    h.files.write(&first.join("잠긴 글.md"), b"locked").unwrap();
    set(&first, false).unwrap();
    std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o555)).unwrap();
    let answer = set(&next, true).unwrap();
    std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!((answer.num("moved"), answer.num("left")), (Some(1.0), Some(1.0)));
    h.files.remove_file(&first.join("잠긴 글.md")).unwrap();
    h.files.remove_file(&next.join("잠긴 글.md")).unwrap();
    // Remembered after a restart, and restoring from the Trash goes to the new folder
    assert_eq!(Files::sandbox(first.parent().unwrap().parent().unwrap().parent().unwrap(), "hub-move-library").unwrap().library(), next);
    h.call(APP, "script.restore", &obj([("undo", undo.into())])).unwrap();
    assert!(next.join("같은 영상.md").exists());

    // Switching without moving leaves every file in place
    assert_eq!(set(&first, false).unwrap().num("moved"), Some(0.0));
    assert_eq!((names(&next).len(), names(&first).len()), (4, 0));
    assert_eq!(h.call(APP, "script.list", &Json::Null).unwrap().get("scripts").and_then(Json::as_arr).unwrap().len(), 0);
}

#[test]
fn old_logs_and_unused_pictures_are_removed() {
    let h = hub("hub-tidy-more");
    both(&h);
    put(&h, "글.md", "aaaaaaaaaaa", "말");
    ask(&h, APP, "bbbbbbbbbbb");
    let write = |folder: &str, name: &str| { h.files.create_dir(&h.files.data().join(folder)).unwrap(); h.files.write(&h.files.data().join(folder).join(name), b"x").unwrap(); };
    let day = |ago: i64| time::iso_utc(time::now_millis() - ago * 86_400_000)[..10].to_string();
    for name in [format!("{}.jsonl", day(15)), format!("{}.jsonl", day(13)), "내 메모.jsonl".into(), "1 메모.jsonl".into(), "2020-01-01.txt".into()] { write("logs", &name); }
    for name in ["aaaaaaaaaaa.jpg", "bbbbbbbbbbb.jpg", "ccccccccccc.jpg", "내 그림.jpg"] { write("thumbs", name); }
    let there = |folder: &str, name: &str| h.files.data().join(folder).join(name).exists();

    // Keep thumbnails while the library can't be found
    let away = h.files.library().with_file_name("잠깐");
    if away.exists() { h.files.remove_dir_all(&away).unwrap(); }
    h.files.rename(&h.files.data().parent().unwrap().join("library"), &away).unwrap();
    h.tidy();
    assert!(there("thumbs", "aaaaaaaaaaa.jpg") && there("thumbs", "ccccccccccc.jpg"));
    h.files.rename(&away, &h.files.library()).unwrap();
    h.tidy();
    assert!(!there("logs", &format!("{}.jsonl", day(15))) && there("logs", &format!("{}.jsonl", day(13))));
    assert!(there("logs", "내 메모.jsonl") && there("logs", "1 메모.jsonl") && there("logs", "2020-01-01.txt"));
    assert_eq!(["aaaaaaaaaaa.jpg", "bbbbbbbbbbb.jpg", "ccccccccccc.jpg", "내 그림.jpg"].map(|n| there("thumbs", n)), [true, true, false, true]);
}

#[test]
fn scripts_kept_aside_return_when_the_folder_does() {
    let h = hub("hub-lost");
    both(&h);
    let path = put(&h, "글.md", "aaaaaaaaaaa", "따로 둔 말");
    let text = std::fs::read(&path).unwrap();
    h.files.remove_dir_all(&h.files.library()).unwrap_or_else(|_| for f in std::fs::read_dir(h.files.library()).unwrap() { h.files.remove_file(&f.unwrap().path()).unwrap() });
    let _ = std::fs::remove_dir(h.files.library());
    let aside = h.files.create_dir(&h.files.data().join("unsaved")).unwrap();
    h.files.write(&aside.join("글.md"), &text).unwrap();
    let list = h.call(APP, "script.list", &Json::Null).unwrap();
    assert_eq!((list.get("lost").and_then(Json::as_bool), list.get("scripts").and_then(Json::as_arr).unwrap().len()), (Some(true), 1), "폴더가 없어도 따로 둔 글은 보인다");
    assert_eq!(list.get("scripts").and_then(Json::as_arr).unwrap()[0].get("unsaved"), Some(&Json::Bool(true)));
    let undo = h.call(APP, "script.trash", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert!(matches!(h.call(APP, "script.list", &Json::Null), Err(Fail::Because(Why::NoLibrary, _))));
    h.call(APP, "script.restore", &undo).unwrap();
    assert_eq!(h.call(APP, "script.read", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap().str("title"), Some("제목"), "따로 둔 글도 읽을 수 있다");
    assert_eq!(ask(&h, AI, "aaaaaaaaaaa").str("state"), Some("done"), "다시 받아쓰지 않는다");
    h.files.create_dir(&h.files.library()).unwrap();
    assert_eq!(h.call(APP, "script.list", &Json::Null).unwrap().get("lost").and_then(Json::as_bool), Some(false));
    assert_eq!(std::fs::read_dir(h.files.library()).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 0);
}

#[test]
fn a_folder_that_cannot_be_written_shows_the_new_script_and_says_so_once() {
    use std::os::unix::fs::PermissionsExt;
    let h = hub("hub-readonly");
    both(&h);
    let path = put(&h, "글.md", "aaaaaaaaaaa", "예전 말");
    let aside = h.files.create_dir(&h.aside()).unwrap();
    for f in std::fs::read_dir(&aside).unwrap() { h.files.remove_file(&f.unwrap().path()).unwrap(); }
    let fresh = std::fs::read_to_string(&path).unwrap().replace("예전 말", "새 말");
    h.files.write(&aside.join("글.md"), fresh.as_bytes()).unwrap();
    h.files.write(&redo_mark(&aside, "aaaaaaaaaaa"), b"").unwrap();
    std::fs::set_permissions(h.files.library(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let logged = || std::fs::read_dir(h.files.data().join("logs")).into_iter().flatten().map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap().matches("library.missing").count()).sum::<usize>();
    let before = logged();
    let lists: Vec<_> = (0..3).map(|_| h.call(APP, "script.list", &Json::Null).unwrap()).collect();
    let read = h.call(AI, "script.read", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    let trash = h.call(APP, "script.trash", &obj([("path", path.to_string_lossy().into_owned().into())]));
    let times = logged() - before;
    std::fs::set_permissions(h.files.library(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(lists.iter().all(|l| l.get("lost").and_then(Json::as_bool) == Some(true) && l.num("total") == Some(1.0)));
    assert!(read.to_string().contains("새 말"));
    assert!(matches!(trash, Err(Fail::Because(Why::Locked, _))), "지우지 못한 까닭을 알린다");
    assert_eq!(times, 1);
    assert_eq!(h.call(APP, "script.list", &Json::Null).unwrap().get("lost").and_then(Json::as_bool), Some(false));
    assert!(std::fs::read_to_string(&path).unwrap().contains("새 말"), "쓸 수 있게 되면 예전 글의 자리로 옮긴다");
    // Without a redo, the library's text doesn't change
    h.files.write(&path, fresh.replace("새 말", "고친 말").as_bytes()).unwrap();
    h.files.write(&aside.join("글.md"), fresh.as_bytes()).unwrap();
    h.call(APP, "script.list", &Json::Null).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("고친 말"));
    assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 0);
}

#[test]
fn choosing_another_language_while_redoing_starts_over_in_it() {
    let h = hub("hub-relang");
    both(&h);
    let path = put(&h, "글.md", "aaaaaaaaaaa", "말");
    let redo = |language: Option<&str>| h.call(AI, "script.redo", &obj([("videoId", "aaaaaaaaaaa".into()), ("language", language.map(str::to_string).into())])).unwrap();
    ask(&h, APP, "bbbbbbbbbbb");
    h.lock().jobs[0].language = Some("ja".into());
    redo(None);
    let (job, stop) = h.next().unwrap();
    assert_eq!(job.video.id, "aaaaaaaaaaa");
    let part = crate::jobs::Part { start: 0.0, end: 1.0, segments: vec![] };
    redo(None);
    assert!(!stop.is_stopped(), "같은 부탁이면 하던 것을 이어 한다");
    redo(Some("en"));
    assert!(stop.is_stopped());
    h.jobs.add_part("aaaaaaaaaaa", 0, &part).unwrap();
    h.finish(&job, Ok(path));
    assert!(h.jobs.parts("aaaaaaaaaaa").unwrap().is_empty());
    let (job, stop) = h.next().unwrap();
    assert_eq!((job.video.id.as_str(), job.language.as_deref()), ("aaaaaaaaaaa", Some("en")));
    redo(Some("en"));
    assert!(!stop.is_stopped());
}

#[test]
fn asking_to_redo_a_running_job_replaces_the_old_script() {
    let h = hub("hub-redo-running");
    both(&h);
    // It started as a new video while the folder was missing, and then the folder came back
    ask(&h, AI, "aaaaaaaaaaa");
    let (job, stop) = h.next().unwrap();
    put(&h, "글.md", "aaaaaaaaaaa", "말");
    assert!(!h.wants_redo(&job), "시키지 않았으면 예전 글을 바꾸지 않는다");
    h.call(AI, "script.redo", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert!(h.wants_redo(&job) && !stop.is_stopped(), "하던 것을 이어 하고, 다 되면 바꾼다");
    assert!(h.jobs.load().unwrap().0.iter().any(|j| j.video.id == "aaaaaaaaaaa" && j.redo), "꺼졌다 켜져도 남는다");
    ask(&h, AI, "aaaaaaaaaaa");
    assert!(h.wants_redo(&job), "뒤에 그냥 부탁해도 지워지지 않는다");

    // A redo asked for right after deciding to keep the old text means one more run, not done
    let path = h.files.library().join("글.md");
    h.kept("aaaaaaaaaaa");
    h.finish(&job, Ok(path.clone()));
    assert_eq!(h.lock().jobs.len(), 1);
    let (again, _) = h.next().unwrap();
    assert!(again.video.id == "aaaaaaaaaaa" && again.redo);
    h.finish(&again, Ok(path));
    assert!(h.lock().jobs.is_empty());
}

#[test]
fn waiting_ones_move_but_never_before_the_running_one() {
    let h = hub("hub-move");
    both(&h);
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"] { ask(&h, APP, id); }
    h.next().unwrap();
    let go = |who, id: &str, before: Option<&str>| h.call(who, "job.move", &obj([("videoId", id.into()), ("before", before.map(str::to_string).into())]));
    go(APP, "ddddddddddd", Some("bbbbbbbbbbb")).unwrap();
    assert_eq!(line(&h), "adbc");
    go(APP, "ddddddddddd", None).unwrap();
    assert_eq!(line(&h), "abcd");
    go(APP, "ccccccccccc", Some("aaaaaaaaaaa")).unwrap();
    assert_eq!(line(&h), "acbd", "지금 하는 것보다 앞으로는 가지 않는다");
    go(APP, "ccccccccccc", Some("ccccccccccc")).unwrap();
    assert!(matches!(go(APP, "aaaaaaaaaaa", None), Err(Fail::Because(Why::NotWaiting, _))));
    assert!(matches!(go(APP, "ddddddddddd", Some("zzzzzzzzzzz")), Err(Fail::Because(Why::NotWaiting, _))));
    assert!(matches!(go(AI, "ddddddddddd", None), Err(Fail::Because(Why::AppOnly, _))));
    // The order holds even after enough moves to run out of numbers in between
    for _ in 0..100 { for id in ["bbbbbbbbbbb", "ccccccccccc"] { let first = h.lock().jobs[1].video.id.clone(); go(APP, id, Some(&first)).unwrap(); } }
    assert_eq!(line(&h), "acbd");
    let again = Hub::new(h.files.clone(), h.log.clone()).unwrap();
    assert_eq!(line(&again), "acbd");
}

#[test]
fn the_running_one_is_first_and_new_ai_work_comes_right_after_it() {
    let h = hub("hub-first");
    both(&h);
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"] { ask(&h, APP, id); }
    let (job, _) = h.next().unwrap();
    ask(&h, AI, "ddddddddddd");
    // When the app quits, its video stops and the AI's runs. That one is on top when the app reopens
    let app = h.lock().people.remove(&APP).unwrap();
    h.finish(&job, Err(Fail::Stopped));
    assert_eq!(h.next().unwrap().0.video.id, "ddddddddddd");
    h.lock().people.insert(APP, app);
    assert_eq!(line(&h), "dabc");
    assert_eq!(line(&Hub::new(h.files.clone(), h.log.clone()).unwrap()), "dabc");
    let go = |id: &str, before: Option<&str>| h.call(APP, "job.move", &obj([("videoId", id.into()), ("before", before.map(str::to_string).into())])).unwrap();
    go("bbbbbbbbbbb", Some("aaaaaaaaaaa"));
    assert_eq!(line(&h), "dbac");
    // A new request goes right after the current one, even if the user moved another AI video back
    ask(&h, AI, "eeeeeeeeeee");
    go("eeeeeeeeeee", None);
    ask(&h, AI, "fffffffffff");
    ask(&h, AI, "ggggggggggg");
    assert_eq!(line(&h), "dfgbace");
    // Asking again doesn't undo the place the user chose
    ask(&h, AI, "eeeeeeeeeee");
    assert_eq!(line(&h), "dfgbace");
}

#[test]
fn stopped_work_leaves_nothing_and_can_come_back() {
    let h = hub("hub-stop");
    both(&h);
    ask(&h, APP, "aaaaaaaaaaa");
    ask(&h, APP, "bbbbbbbbbbb");
    let (job, stop) = h.next().unwrap();
    let part = |n| crate::jobs::Part { start: n, end: n + 1.0, segments: vec![] };
    h.jobs.add_part("aaaaaaaaaaa", 0, &part(0.0)).unwrap();
    let sound = h.files.create_dir(&h.files.data().join("audio")).unwrap().join("aaaaaaaaaaa.wav");
    h.files.write(&sound, b"").unwrap();
    let go = |who| h.call(who, "job.stop", &obj([("videoId", "aaaaaaaaaaa".into())]));
    assert!(matches!(go(AI), Err(Fail::Because(Why::AppOnly, _))));
    go(APP).unwrap();
    assert!(stop.is_stopped() && !sound.exists());
    assert_eq!(line(&h), "b");
    // Undo while stopping: it goes to the end and late events don't disturb it
    h.call(APP, "job.add", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    h.progress("aaaaaaaaaaa", State::Transcribing, 50.0);
    assert_eq!(h.lock().jobs[1].state, State::Waiting);
    h.finish(&job, Err(Fail::Stopped));
    assert_eq!(line(&h), "ba");
    assert_eq!(h.lock().jobs[1].state, State::Waiting);
    assert_eq!(h.next().unwrap().0.video.id, "bbbbbbbbbbb");
    // Without undo, what was written while stopping is removed too
    go(APP).unwrap();
    h.jobs.add_part("aaaaaaaaaaa", 3, &part(3.0)).unwrap();
    h.finish(&job, Err(Fail::Stopped));
    assert_eq!(std::fs::read_dir(h.files.data().join("jobs")).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with('a')).count(), 0);
    assert!(matches!(go(APP), Err(Fail::Because(Why::NotWaiting, _))));
}

#[test]
fn a_blocked_one_fails_alone_and_the_rest_goes_right_on() {
    let h = hub("hub-blocked");
    both(&h);
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"] { ask(&h, APP, id); }
    let mut asked = vec![];
    for _ in 0..2 { let (job, _) = h.next().unwrap(); h.finish(&job, fail(Why::Blocked, "")); asked.push(job.video.id); }
    // Runs right away after a restart, without waiting
    let again = Hub::new(h.files.clone(), h.log.clone()).unwrap();
    both(&again);
    assert_eq!(again.next().unwrap().0.video.id, "ccccccccccc");
    // A retry by the user goes to the end
    let retry = |who| h.call(who, "job.retry", &obj([("videoId", "aaaaaaaaaaa".into())]));
    assert!(matches!(retry(AI), Err(Fail::Because(Why::AppOnly, _))));
    retry(APP).unwrap();
    for _ in 0..3 { let (job, _) = h.next().unwrap(); h.finish(&job, fail(Why::Removed, "")); asked.push(job.video.id); }
    assert_eq!(asked.iter().map(|id| &id[..1]).collect::<String>(), "abcda");
}

#[test]
fn everyone_hears_when_a_blocked_one_waits_to_be_tried_again() {
    let h = hub("hub-rested");
    let (tell, heard) = channel();
    h.join(APP, true, &parrot_core::client::version(), tell).unwrap();
    h.call(APP, "watch", &Json::Null).unwrap();
    ask(&h, APP, "aaaaaaaaaaa");
    let (job, stop) = h.next().unwrap();
    h.progress(&job.video.id, State::Downloading, 0.4);
    let last = || heard.try_iter().last().map(|n| { let d = n.get("data").unwrap().clone(); (d.get("retrying").and_then(Json::as_bool), d.num("progress")) });
    assert_eq!(last(), Some((Some(false), Some(0.4))));
    h.retrying(&job.video.id, true);
    assert_eq!(last(), Some((Some(true), Some(0.4))));
    h.retrying(&job.video.id, false);
    assert_eq!(last(), Some((Some(false), Some(0.4))));
    // No events after a stop
    stop.stop();
    h.retrying(&job.video.id, true);
    assert_eq!(last(), None);
}

#[test]
fn a_link_check_ends_when_the_one_who_asked_is_gone() {
    use std::io::Write;
    let h = hub("hub-gone");
    let tool = h.files.create_dir(&h.files.data().join("tools")).unwrap().join("yt-dlp");
    h.files.write(&tool, b"#!/bin/sh\nsleep 30\n").unwrap();
    h.files.make_executable(&tool).unwrap();
    let (mut me, worker) = std::os::unix::net::UnixStream::pair().unwrap();
    let begin = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| crate::server::talk(&h, APP, worker));
        for (method, params) in [("hello", obj([("client", "app".into()), ("version", parrot_core::client::version().into())])), ("video.check", obj([("url", "https://youtu.be/aaaaaaaaaaa".into())]))] {
            writeln!(me, "{}", obj([("id", 1.0.into()), ("method", method.into()), ("params", params)])).unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(h.lock().people.contains_key(&APP));
        drop(me);
    });
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert!(h.lock().people.is_empty());
}

#[test]
fn new_version_does_not_wait_for_a_download() {
    let h = hub("hub-closing");
    both(&h);
    ask(&h, APP, "aaaaaaaaaaa");
    let (_, stop) = h.next().unwrap();
    h.progress("aaaaaaaaaaa", State::Transcribing, 1.0);
    assert!(matches!(h.join(3, true, "999.0.0", channel().0), Err(Why::Replaced)));
    assert!(!h.may_quit() && !stop.is_stopped(), "받아쓰던 조각은 마저 한다");
    h.lock().jobs[0].state = State::Downloading;
    assert!(!h.may_quit() && stop.is_stopped());
}

#[test]
fn only_old_or_ownerless_sound_is_removed() {
    let h = hub("hub-tidy");
    both(&h);
    let audio = h.files.create_dir(&h.files.data().join("audio")).unwrap();
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"] { ask(&h, APP, id); }
    for name in ["aaaaaaaaaaa.wav", "bbbbbbbbbbb.m4a", "ccccccccccc.m4a", "zzzzzzzzzzz.m4a", "zzzzzzzzzzz.m4a.part"] { h.files.write(&audio.join(name), b"").unwrap(); }
    let ago = |days: f64| Some(time::now_millis() as f64 - days * 86_400_000.0);
    { let mut s = h.lock(); for (i, days) in [(1, 6.9), (2, 7.1)] { s.jobs[i].state = State::Failed; s.jobs[i].failed_at = ago(days); } }
    h.tidy();
    assert_eq!(h.jobs.sounds().into_iter().collect::<Vec<_>>(), ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
    assert_eq!(line(&h), "abc", "목록에는 남는다");
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb"] { h.jobs.forget_sound(id).unwrap(); }
}

#[test]
fn reads_what_is_written_so_far() {
    use crate::jobs::Part;
    use crate::whisper::Heard;
    let h = hub("hub-read");
    both(&h);
    let read = |id: &str| h.call(APP, "job.read", &obj([("videoId", id.into())]));
    assert!(matches!(read("aaaaaaaaaaa"), Err(Fail::Because(why, _)) if why.code() == "E-13"), "줄에 없는 영상");
    ask(&h, APP, "aaaaaaaaaaa");
    let text = || read("aaaaaaaaaaa").unwrap().get("paragraphs").and_then(Json::as_arr).unwrap().iter().map(|p| p.str("text").unwrap().to_string()).collect::<Vec<_>>();
    assert!(text().is_empty());
    // Only the first 5 of 100 seconds are done. Don't claim the rest has no speech
    h.jobs.add_part("aaaaaaaaaaa", 0, &Part { start: 0.0, end: 5.0, segments: vec![Heard { start: 1.0, end: 4.0, text: "첫 말".into() }] }).unwrap();
    assert_eq!(text(), ["첫 말"]);
}

#[test]
fn reads_only_files_in_the_list() {
    let h = hub("hub-path");
    both(&h);
    let (inside, outside) = (h.files.library().join("링크 없음.md"), h.files.data().join("outside.md"));
    for p in [&inside, &outside] { h.files.write(p, "# 제목\n\n[00:01] 글\n".as_bytes()).unwrap(); }
    let read = |p: String| h.call(APP, "script.read", &obj([("path", p.into())]));
    let real = std::fs::canonicalize(h.files.library()).unwrap();
    let listed = h.call(APP, "script.list", &Json::Null).unwrap().get("scripts").unwrap().as_arr().unwrap()[0].str("path").unwrap().to_string();
    assert_eq!(read(listed).unwrap().str("title"), Some("제목"));
    for bad in [outside.display().to_string(), format!("{}/../data/outside.md", real.display()), "/etc/passwd".into(), String::new()] { assert!(matches!(read(bad.clone()), Err(Fail::Because(Why::NotFound, _))), "{bad}"); }
}

#[test]
fn a_file_that_cannot_be_read_is_not_a_missing_one() {
    use std::os::unix::fs::PermissionsExt;
    let h = hub("hub-bad-file");
    both(&h);
    let read = || h.call(APP, "script.read", &obj([("videoId", "aaaaaaaaaaa".into())]));
    let bad = |what: &str| assert!(matches!(read(), Err(Fail::Because(Why::BadFile, _))), "{what}");
    let fresh = || { let p = put(&h, "글.md", "aaaaaaaaaaa", "말"); h.call(APP, "script.list", &Json::Null).unwrap(); assert!(read().is_ok()); p };

    let path = fresh();
    let allow = |mode| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    bad("권한이 없음");
    allow(0o600);
    assert!(read().is_ok(), "권한이 돌아오면 다시 읽는다");
    for (what, bytes) in [("머리말까지 깨짐", &b"\xff\xfe\x00\x81"[..]), ("비었음", b""), ("글만 깨짐", "# 제목\n\n- 링크: https://www.youtube.com/watch?v=aaaaaaaaaaa\n\n\u{0}".as_bytes())] {
        fresh();
        let mut bytes = bytes.to_vec();
        if what == "글만 깨짐" { bytes.extend(b"\xff\xfe\x81"); }
        h.files.write(&path, &bytes).unwrap();
        bad(what);
    }
    // If a single character is broken, show the rest
    fresh();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend(b"\n[00:09] \xff\n");
    h.files.write(&path, &bytes).unwrap();
    assert!(read().is_ok());
    // A file whose link the user removed isn't broken
    h.files.write(&path, "# 제목\n\n[00:01] 글\n".as_bytes()).unwrap();
    assert!(matches!(read(), Err(Fail::Because(Why::NotFound, _))));
    fresh();
    h.files.remove_file(&path).unwrap();
    assert!(matches!(read(), Err(Fail::Because(Why::NotFound, _))), "없어진 파일은 없는 글이다");
}

#[test]
fn older_callers_never_replace_a_newer_worker() {
    let h = hub("hub-version");
    assert!(h.join(1, true, "0.0.0", channel().0).is_ok());
    assert!(matches!(h.join(2, false, "99.0.0", channel().0), Err(Why::Replaced)));
    assert!(matches!(h.join(3, false, "0.0.0", channel().0), Err(Why::Replaced)), "꺼지는 중에는 받지 않는다");
    assert!(h.may_quit() && h.next().is_none());
}

#[test]
fn broken_job_files_do_not_stop_the_rest() {
    let h = hub("hub-broken");
    both(&h);
    ask(&h, APP, "aaaaaaaaaaa");
    h.files.write(&h.files.data().join("jobs/bbbbbbbbbbb.json"), b"{\"videoId\"").unwrap();
    let again = Hub::new(h.files.clone(), h.log.clone()).unwrap();
    let s = again.lock();
    assert_eq!(s.jobs.iter().map(|j| (j.video.id.as_str(), j.state)).collect::<Vec<_>>(), [("aaaaaaaaaaa", State::Waiting), ("bbbbbbbbbbb", State::Failed)]);
    assert!(h.files.data().join("jobs/broken/bbbbbbbbbbb.json").is_file());
    drop(s);
    // Asking again uses freshly fetched details, not the ones that only have an ID
    both(&again);
    let video = Video { id: "bbbbbbbbbbb".into(), title: "진짜 제목".into(), channel: "채널".into(), seconds: 90.0, uploaded: "2026-01-01".into() };
    again.lock().checked.insert(video.id.clone(), video.clone());
    let answer = again.call(AI, "job.add", &obj([("videoId", "bbbbbbbbbbb".into())])).unwrap();
    assert_eq!(answer.get("video").unwrap().num("duration"), Some(90.0));
    let loaded = again.jobs.load().unwrap().0;
    let saved = loaded.iter().find(|j| j.video.id == "bbbbbbbbbbb").unwrap();
    assert_eq!((&saved.video, saved.state), (&video, State::Waiting));
}

fn pretend(h: &Hub, (name, item): setup::File) { h.files.append(&h.files.data().join(name)).unwrap().set_len(item.size).unwrap(); }
fn state(h: &Hub, id: &str) -> (String, Option<String>) {
    let s = h.lock();
    let v = s.view(s.job(id).unwrap());
    (v.str("state").unwrap().into(), v.get("need").map(|n| n.str("state").unwrap().into()))
}
/// It was heard, and it is all in `language`
fn heard(h: &Hub, job: &Job, language: &str) {
    h.lock().jobs.iter_mut().find(|j| j.video.id == job.video.id).unwrap().runs = vec![Run { start: 0.0, end: 100.0, language: language.into() }];
    h.finish(job, Err(Fail::Stopped));
}
fn with_tiny(name: &str) -> Hub {
    let h = hub(name);
    both(&h);
    pretend(&h, pack_for("ko").unwrap().file);
    h.call(APP, "setup.use", &obj([("model", "TinyASR".into())])).unwrap();
    h
}

#[test]
fn whoever_had_whisper_keeps_it_until_they_choose() {
    let h = hub("hub-model-choice");
    both(&h);
    let status = |h: &Hub| { let v = h.call(APP, "setup.status", &obj([("languages", vec![Json::from("fil-PH"), "ko-KR".into(), "en".into()].into())])).unwrap(); (v.str("state").unwrap().to_string(), v.str("use").unwrap().to_string(), v.str("language").unwrap().to_string()) };
    assert_eq!(status(&h), ("ready".into(), MODEL_NAME.into(), "ko".into()));
    assert!(matches!(h.call(AI, "setup.use", &obj([("model", "TinyASR".into())])), Err(Fail::Because(Why::AppOnly, _))));
    assert!(h.call(APP, "setup.use", &obj([("model", "x".into())])).is_err());
    ask(&h, APP, "aaaaaaaaaaa");
    ask(&h, APP, "bbbbbbbbbbb");
    let (job, _) = h.next().unwrap();
    assert_eq!(job.model, Some(Engine::Whisper));
    // Not there yet: the old one stays in use while it downloads, and after a cancel
    h.call(APP, "setup.use", &obj([("model", "TinyASR".into())])).unwrap();
    assert_eq!(status(&h).0, "downloading");
    assert_eq!(status(&h).1, MODEL_NAME);
    h.call(APP, "setup.cancel", &Json::Null).unwrap();
    assert_eq!(status(&h).0, "ready");
    h.call(APP, "setup.use", &obj([("model", "TinyASR".into())])).unwrap();
    pretend(&h, pack_for("ko").unwrap().file);
    h.download(&[VAD, LID, pack_for("ko").unwrap().file]);
    assert_eq!(status(&h), ("ready".into(), "TinyASR".into(), "ko".into()));
    assert_eq!(h.lock().jobs[0].model, Some(Engine::Whisper), "하던 영상은 그 모델로 끝낸다");
    h.finish(&job, Err(Fail::Stopped));
    let again = Hub::new(h.files.clone(), h.log.clone()).unwrap();
    both(&again);
    assert_eq!(again.next().unwrap().0.model, Some(Engine::Whisper), "껐다 켜도 그대로다");
    again.finish(&job, fail(Why::Removed, ""));
    assert_eq!(again.next().unwrap().0.model, Some(Engine::Tiny));
}

#[test]
fn a_video_in_another_language_waits_for_a_yes_and_lets_the_rest_go() {
    let h = with_tiny("hub-model-need");
    for id in ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"] { ask(&h, APP, id); }
    let (job, _) = h.next().unwrap();
    heard(&h, &job, "en");
    assert_eq!(state(&h, "aaaaaaaaaaa"), ("model".into(), Some("none".into())));
    assert!(h.lock().wants.is_empty(), "허락 없이 받지 않는다");
    let (now, _) = h.next().unwrap();
    assert_eq!(now.video.id, "bbbbbbbbbbb");
    h.call(APP, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(state(&h, "aaaaaaaaaaa").1.as_deref(), Some("downloading"));
    h.call(APP, "job.model.cancel", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(state(&h, "aaaaaaaaaaa").1.as_deref(), Some("none"));
    h.call(APP, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    // Removing the video stops its download, and undoing asks again
    h.call(APP, "job.stop", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert!(h.lock().wants.is_empty());
    ask(&h, APP, "ddddddddddd");
    h.lock().jobs.last_mut().unwrap().model = Some(Engine::Tiny);
    h.lock().jobs.last_mut().unwrap().runs = vec![Run { start: 0.0, end: 9.0, language: "en".into() }];
    h.call(APP, "job.model", &obj([("videoId", "ddddddddddd".into())])).unwrap();
    pretend(&h, pack_for("en").unwrap().file);
    h.download(&[pack_for("en").unwrap().file]);
    assert_eq!(state(&h, "ddddddddddd"), ("waiting".into(), None));
    assert_eq!(line(&h), "bdc", "다 받으면 하던 영상 바로 뒤로 간다");
    assert_eq!(line(&Hub::new(h.files.clone(), h.log.clone()).unwrap()), "bdc");
}

#[test]
fn an_ai_never_downloads_without_being_told_to() {
    let h = with_tiny("hub-model-ai");
    h.leave(APP);
    ask(&h, AI, "aaaaaaaaaaa");
    let (job, _) = h.next().unwrap();
    heard(&h, &job, "en");
    ask(&h, AI, "aaaaaaaaaaa");
    assert!(h.lock().wants.is_empty(), "다시 부탁해도 받지 않는다");
    let quit = |h: &Hub| { { let mut s = h.lock(); let old = Instant::now() - LINGER * 2; s.app_seen = old; s.anyone_seen = old; s.people.clear(); } h.may_quit() };
    h.call(AI, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert!(!quit(&h) && h.lock().wants.len() == 1, "허락받은 것은 앱이 없어도 받는다");
    h.lock().wants.clear();
    assert!(quit(&h), "대답을 기다리는 영상 때문에 계속 켜져 있지 않는다");
    // Someone who only has Whisper is asked even for the small language model
    let h = hub("hub-model-ai-whisper");
    both(&h);
    h.files.remove_file(&h.files.data().join(LID.0)).unwrap();
    ask(&h, AI, "aaaaaaaaaaa");
    ask(&h, APP, "bbbbbbbbbbb");
    assert_eq!((state(&h, "aaaaaaaaaaa").0.as_str(), state(&h, "bbbbbbbbbbb").0.as_str()), ("model", "waiting"));
}

#[test]
fn a_language_tiny_does_not_know_is_offered_to_whisper() {
    let h = with_tiny("hub-model-swap");
    ask(&h, APP, "aaaaaaaaaaa");
    let (job, _) = h.next().unwrap();
    heard(&h, &job, "ne");
    let need = { let s = h.lock(); s.view(&s.jobs[0]).get("need").cloned().unwrap() };
    assert_eq!((need.get("swap"), need.num("size"), need.str("model")), (Some(&Json::Bool(true)), Some(0.0), Some(MODEL_NAME)));
    h.call(APP, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(h.next().unwrap().0.model, Some(Engine::Whisper));
    assert_eq!(h.lock().models().engine, Engine::Tiny, "설정은 바뀌지 않는다");
}

#[test]
fn redoing_with_a_model_that_is_not_there_holds_the_line() {
    let h = with_tiny("hub-model-redo");
    h.files.remove_file(&h.files.data().join(MODEL.0)).unwrap();
    put(&h, "글.md", "aaaaaaaaaaa", "말");
    h.call(APP, "script.redo", &obj([("videoId", "aaaaaaaaaaa".into()), ("model", MODEL_NAME.into())])).unwrap();
    ask(&h, APP, "bbbbbbbbbbb");
    assert_eq!(state(&h, "aaaaaaaaaaa").1.as_deref(), Some("downloading"));
    { let s = h.lock(); let n = s.models().need(&s.jobs[0]).unwrap(); assert!(s.holds_the_line(&s.jobs[0], &n)); }
    pretend(&h, MODEL);
    h.download(&[MODEL]);
    assert_eq!(line(&h), "ab");
    let (job, _) = h.next().unwrap();
    assert_eq!((job.video.id.as_str(), job.model), ("aaaaaaaaaaa", Some(Engine::Whisper)));
    assert_eq!(h.lock().models().engine, Engine::Tiny);
}

#[test]
fn a_download_a_video_waits_for_outlives_the_switch_it_came_with() {
    let h = hub("hub-model-shared");
    both(&h);
    let (pack, tiny) = (pack_for("en").unwrap().file, obj([("model", "TinyASR".into())]));
    let waiting = |id: &str, from: From| {
        ask(&h, if from == From::App { APP } else { AI }, id);
        let mut s = h.lock();
        let at = s.place_of(id).unwrap();
        s.jobs[at].model = Some(Engine::Tiny);
        s.jobs[at].runs = vec![Run { start: 0.0, end: 9.0, language: "en".into() }];
    };
    // The switch to TinyASR is already getting what this video was allowed to get
    h.call(APP, "setup.use", &tiny).unwrap();
    waiting("aaaaaaaaaaa", From::App);
    h.call(APP, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    h.call(APP, "setup.use", &obj([("model", MODEL_NAME.into())])).unwrap();
    assert_eq!(state(&h, "aaaaaaaaaaa").1.as_deref(), Some("downloading"), "모델을 도로 바꿔도 영상이 기다리던 것은 받는다");
    pretend(&h, pack);
    h.download(&[VAD, LID, pack]);
    assert_eq!((state(&h, "aaaaaaaaaaa").1, h.lock().models().engine), (None, Engine::Whisper));
    h.call(APP, "job.stop", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    h.files.remove_file(&h.files.data().join(pack.0)).unwrap();

    // No one said yes for the AI's video, so a cancelled switch leaves nothing to download
    h.call(APP, "setup.use", &tiny).unwrap();
    waiting("bbbbbbbbbbb", From::Ai);
    h.call(APP, "setup.cancel", &Json::Null).unwrap();
    assert!(h.lock().wants.is_empty(), "허락받지 않은 영상 때문에 받지 않는다");

    // The user said yes to the AI while the app was getting the same file
    h.call(APP, "setup.use", &tiny).unwrap();
    h.call(AI, "job.model", &obj([("videoId", "bbbbbbbbbbb".into())])).unwrap();
    { let mut s = h.lock(); s.people.retain(|_, p| !p.app); s.app_seen = Instant::now() - LINGER * 2; }
    assert!(!h.may_quit());
    assert_eq!(state(&h, "bbbbbbbbbbb").1.as_deref(), Some("downloading"), "앱을 꺼도 허락받은 것은 받는다");
}

#[test]
fn cancelling_a_download_that_just_finished_is_fine() {
    let h = with_tiny("hub-model-late-cancel");
    ask(&h, APP, "aaaaaaaaaaa");
    let answer = h.call(APP, "job.model.cancel", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(answer.str("state"), Some("waiting"));
}

#[test]
fn an_ai_that_was_cut_off_can_run_the_same_download_again() {
    let h = with_tiny("hub-model-again");
    put(&h, "글.md", "aaaaaaaaaaa", "말");
    let again = |who: u64, id: &str| h.call(who, "job.model", &obj([("videoId", id.into())]));
    assert_eq!(again(AI, "aaaaaaaaaaa").unwrap().str("state"), Some("done"), "그사이 다 됐으면 그 글을 준다");
    assert!(matches!(again(AI, "bbbbbbbbbbb"), Err(Fail::Because(Why::NotWaiting, _))));
}

#[test]
fn a_running_video_an_ai_asks_for_too_downloads_nothing_without_a_yes() {
    // The app's videos get the small language model along the way, but this one becomes the AI's while it runs
    let h = hub("hub-model-ai-joins");
    both(&h);
    h.files.remove_file(&h.files.data().join(LID.0)).unwrap();
    let audio = h.files.create_dir(&h.files.data().join("audio")).unwrap();
    h.files.write(&audio.join("aaaaaaaaaaa.wav"), b"").unwrap();
    ask(&h, APP, "aaaaaaaaaaa");
    let (job, stop) = h.next().unwrap();
    ask(&h, AI, "aaaaaaaaaaa");
    let begin = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| h.run_job(&job, &stop));
        while h.lock().now.is_some() && begin.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(20)); }
        stop.stop();
    });
    assert!(begin.elapsed() < Duration::from_secs(5), "받으려 하지 않고 바로 물어본다");
    assert_eq!(state(&h, "aaaaaaaaaaa"), ("model".into(), Some("none".into())));
}

#[test]
fn cancelling_for_one_video_goes_on_for_the_others() {
    let h = with_tiny("hub-model-cancel-one");
    let (a, b) = ("aaaaaaaaaaa", "bbbbbbbbbbb");
    for id in [a, b] { ask(&h, APP, id); }
    for id in [a, b] { let (job, _) = h.next().unwrap(); assert_eq!(job.video.id, id); heard(&h, &job, "en"); }
    let call = |what: &str, id: &str| h.call(APP, what, &obj([("videoId", id.into())])).unwrap();
    let states = || [a, b].map(|id| state(&h, id).1.unwrap());
    call("job.model", a);
    call("job.model", b);
    call("job.model.cancel", a);
    assert_eq!(states(), ["none", "downloading"]);
    // Saying yes again joins the same download
    call("job.model", a);
    assert_eq!((states(), h.lock().wants.len()), (["downloading".to_string(), "downloading".to_string()], 1));
    for id in [b, a] { call("job.model.cancel", id); }
    assert_eq!(states(), ["none", "none"]);
    assert!(h.lock().wants.is_empty(), "기다리는 영상이 없으면 받지 않는다");
}

#[test]
fn cancelling_whisper_for_a_language_tiny_does_not_know_shows_why_again() {
    let h = with_tiny("hub-model-swap-cancel");
    h.files.remove_file(&h.files.data().join(MODEL.0)).unwrap();
    ask(&h, APP, "aaaaaaaaaaa");
    let (job, _) = h.next().unwrap();
    heard(&h, &job, "ne");
    let swap = || { let s = h.lock(); let need = s.view(&s.jobs[0]).get("need").cloned().unwrap(); (need.get("swap") == Some(&Json::Bool(true)), need.str("state").unwrap().to_string()) };
    assert_eq!(swap(), (true, "none".into()));
    h.call(APP, "job.model", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(swap(), (false, "downloading".into()));
    h.call(APP, "job.model.cancel", &obj([("videoId", "aaaaaaaaaaa".into())])).unwrap();
    assert_eq!(swap(), (true, "none".into()));
    assert!(h.lock().wants.is_empty());
}

#[test]
fn the_downloader_comes_with_the_first_model_only() {
    let h = hub("hub-model-tool");
    both(&h);
    let size = || { let v = h.call(APP, "setup.status", &obj([("languages", vec![Json::from("ko")].into())])).unwrap(); (v.get("ready") == Some(&Json::Bool(true)), v.get("models").unwrap().as_arr().unwrap()[0].num("size").unwrap() as u64) };
    let model = setup::size_of(&[VAD, LID, pack_for("ko").unwrap().file]);
    assert_eq!(size(), (true, model));
    h.files.remove_file(&h.files.data().join(TOOL.0)).unwrap();
    assert_eq!(size(), (false, model + TOOL.1.size));
    // A newer version has another size
    h.files.write(&h.files.data().join(TOOL.0), b"newer").unwrap();
    assert!(!size().0, "실행할 수 없으면 아직 없는 것이다");
    h.files.make_executable(&h.files.data().join(TOOL.0)).unwrap();
    assert_eq!(size(), (true, model));
}
