//! Reads the transcript files in the library folder. The list is always built from the files there, so it can't disagree with them.
//!
//! Only the head of each file is kept in memory, to keep the worker small. The text is read from the file when it is opened or searched.
use crate::script::{read, read_head, Head, Script};
use crate::search::look;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};

/// One file in the folder. Not read again while its size and modified time stay the same.
#[derive(Clone)]
pub struct Entry { pub path: PathBuf, size: u64, pub modified: SystemTime, pub script: Arc<Head>,
    /// Whether the file has transcript text. With neither a link nor text, it isn't one of ours
    talks: bool }

impl Entry {
    pub fn open(path: &Path) -> io::Result<Entry> {
        let meta = std::fs::metadata(path)?;
        let (head, talks) = read_head(path)?;
        Ok(Entry { path: path.to_path_buf(), size: meta.len(), modified: meta.modified()?, script: Arc::new(head), talks })
    }

    /// Reads the whole text. An error if it was deleted meanwhile or can't be read
    pub fn read(&self) -> io::Result<Script> { read(&self.path) }

    pub fn to_json(&self) -> Json {
        let s = &self.script;
        obj([("videoId", s.id.clone().into()), ("title", s.title.as_str().into()), ("channel", s.channel.as_str().into()), ("seconds", s.seconds.into()),
            ("uploadDate", s.uploaded.as_str().into()), ("written", s.written.as_str().into()), ("language", s.language.as_str().into()), ("path", self.path.to_string_lossy().into_owned().into()),
            ("modified", self.modified.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64).into())])
    }

    /// Returns the list entry plus the matches for `needle`. `None` if there are none
    fn found(&self, needle: &str, most: usize) -> Option<Json> {
        let (count, hits) = look(&self.read().ok()?, needle, most)?;
        let Json::Obj(mut items) = self.to_json() else { return None };
        items.push(("count".into(), count.into()));
        items.push(("hits".into(), hits.into()));
        Some(Json::Obj(items))
    }
}

/// Transcripts that contain `needle`, in the order of `list`, each with the number of matches and the first `most` places.
/// Reads the files on every search, so the work is split over threads. Call it without holding the queue lock.
pub fn search(list: &[Entry], needle: &str, most: usize) -> Vec<Json> {
    if needle.is_empty() { return Vec::new(); }
    let threads = (list.len() / 16).clamp(1, std::thread::available_parallelism().map_or(4, |n| n.get()));
    let next = AtomicUsize::new(0);
    let one = || {
        let mut mine = Vec::new();
        while let Some((i, e)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, list.get(i)?))) {
            if let Some(found) = e.found(needle, most) { mine.push((i, found)); }
        }
        mine
    };
    let mut all: Vec<(usize, Json)> = std::thread::scope(|s| {
        let others: Vec<_> = (1..threads).map(|_| s.spawn(one)).collect();
        let mut all = one();
        for o in others { all.extend(o.join().unwrap_or_default()); }
        all
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, found)| found).collect()
}

#[derive(Default)]
pub struct Library { seen: HashMap<PathBuf, Entry>,
    /// List built from `seen`. Rebuilt only when the folder changes
    listed: Vec<Entry> }

/// Copies a transcript to another folder. Keeps the modified time, because the order of the list and the choice between duplicates depend on it.
/// If an identical file is already there, uses it, so repeating an interrupted move makes no duplicates. `taken` tells which paths are already used for other files.
/// Returns the new path and whether it was created now.
pub fn copy_into(files: &Files, from: &Path, folder: &Path, taken: &dyn Fn(&Path) -> bool) -> io::Result<(PathBuf, bool)> {
    let text = std::fs::read(from)?;
    let same = |p: &Path| !taken(p) && p.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == text.len() as u64) && std::fs::read(p).is_ok_and(|t| t == text);
    let (stem, ext) = (from.file_stem().unwrap_or_default().to_string_lossy(), from.extension().unwrap_or_default().to_string_lossy());
    let name = |n: usize| if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} {n}.{ext}") };
    let to = (1..).map(|n| folder.join(name(n))).find(|p| p.symlink_metadata().is_err() || same(p)).ok_or(io::ErrorKind::AlreadyExists)?;
    if to.symlink_metadata().is_ok() { return Ok((to, false)); }
    files.write(&to, &text)?;
    files.append(&to)?.set_modified(std::fs::metadata(from)?.modified()?)?;
    Ok((to, true))
}

impl Library {
    /// Every transcript file we know of. Includes both files when a video has two
    pub fn files(&self) -> Vec<PathBuf> { let mut all: Vec<_> = self.seen.keys().cloned().collect(); all.sort(); all }

    /// The file was moved. Its content is the same, so it isn't read again
    pub fn moved(&mut self, from: &Path, to: &Path) {
        if let Some(e) = self.seen.remove(from) { self.seen.insert(to.to_path_buf(), Entry { path: to.to_path_buf(), ..e }); }
        self.listed = self.sorted();
    }

    /// Reads only the files that changed. `true` if anything did
    ///
    /// `aside` is where transcripts are kept while the library folder can't be used. If the library folder is missing, keeps only those and returns an error.
    pub fn refresh(&mut self, folder: &Path, aside: &Path) -> io::Result<bool> {
        let mut now = HashMap::new();
        let mut changed = false;
        let (files, lost) = match std::fs::read_dir(folder) { Ok(files) => (Some(files), None), Err(e) => (None, Some(e)) };
        for entry in files.into_iter().flatten().chain(std::fs::read_dir(aside).into_iter().flatten()) {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if hidden || path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("md")) { continue; }
            // A file that was deleted meanwhile or can't be read counts as missing
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let (size, modified) = (meta.len(), meta.modified()?);
            let before = self.seen.remove(&path);
            let had = before.is_some();
            let entry = match before.filter(|e| e.size == size && e.modified == modified) {
                Some(e) => e,
                None => {
                    // An unreadable file is a change only if it was in the list. Otherwise the UI would redraw forever
                    let Ok((head, talks)) = read_head(&path) else { changed |= had; continue };
                    changed = true;
                    Entry { path: path.clone(), size, modified, script: Arc::new(head), talks }
                }
            };
            now.insert(path, entry);
        }
        changed |= !self.seen.is_empty();
        self.seen = now;
        if changed { self.listed = self.sorted(); }
        lost.map_or(Ok(changed), Err)
    }

    /// Newest transcripts first. If a video has two files, only the last modified one is listed. Files that aren't ours are left out.
    pub fn list(&self) -> &[Entry] { &self.listed }

    fn sorted(&self) -> Vec<Entry> {
        let mut newest: HashMap<&str, &Entry> = HashMap::new();
        let mut out = Vec::new();
        for e in self.seen.values().filter(|e| e.script.id.is_some() || e.talks) {
            match e.script.id.as_deref() {
                None => out.push(e.clone()),
                Some(id) => { let slot = newest.entry(id).or_insert(e); if (e.modified, &e.path) > (slot.modified, &slot.path) { *slot = e; } }
            }
        }
        out.extend(newest.into_values().cloned());
        out.sort_by(|a, b| (&b.script.written, b.modified, &b.path).cmp(&(&a.script.written, a.modified, &a.path)));
        out
    }

    /// Transcripts directly inside `folder`. Tells those kept aside from those in the library
    pub fn inside(&self, folder: &Path) -> Vec<Entry> { self.seen.values().filter(|e| e.path.parent() == Some(folder)).cloned().collect() }

    pub fn at(&self, path: &str) -> Option<Entry> { self.seen.get(Path::new(path)).cloned() }

    pub fn find(&self, id: &str) -> Option<Entry> {
        self.seen.values().filter(|e| e.script.id.as_deref() == Some(id)).max_by(|a, b| (a.modified, &a.path).cmp(&(b.modified, &b.path))).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parrot_core::files::Files;

    #[test]
    fn follows_the_folder() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "library").unwrap();
        for f in std::fs::read_dir(files.library()).unwrap() { files.remove_file(&f.unwrap().path()).unwrap(); }
        let put = |name: &str, text: &str| files.write(&files.library().join(name), text.as_bytes()).unwrap();
        let script = |id: &str, day: &str| format!("# 제목 {id}\n\n- 링크: https://www.youtube.com/watch?v={id}\n- 받아쓴 날: {day}\n\n[00:01] 말\n");
        let mut lib = Library::default();
        let titles = |lib: &Library| lib.list().iter().map(|e| e.script.title.clone()).collect::<Vec<_>>();
        assert!(!lib.refresh(&files.library(), Path::new("없음")).unwrap());

        put("a.md", &script("aaaaaaaaaaa", "2026-12-01"));
        put("b.md", &script("bbbbbbbbbbb", "2026-12-03"));
        put("c.MD", &script("ccccccccccc", "2026-12-02"));
        put("내 메모.md", "그냥 메모");
        put(".숨김.md", &script("ddddddddddd", "2026-12-09"));
        put("그림.png", "x");
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap());
        assert_eq!(titles(&lib), ["제목 bbbbbbbbbbb", "제목 ccccccccccc", "제목 aaaaaaaaaaa"]);
        assert!(!lib.refresh(&files.library(), Path::new("없음")).unwrap(), "그대로면 바뀐 것이 없다");

        std::thread::sleep(std::time::Duration::from_millis(20));
        put("a 고친 것.md", &script("aaaaaaaaaaa", "2026-12-01").replace("제목", "고친 제목"));
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap());
        assert_eq!(lib.find("aaaaaaaaaaa").unwrap().script.title, "고친 제목 aaaaaaaaaaa");
        assert_eq!(lib.list().len(), 3);

        // An unreadable file or a folder named like a Markdown file counts as missing, and shows up once it can be read
        use std::os::unix::fs::PermissionsExt;
        let allow = |mode| std::fs::set_permissions(files.library().join("c.MD"), std::fs::Permissions::from_mode(mode)).unwrap();
        files.create_dir(&files.library().join("폴더.md")).unwrap();
        assert!(!lib.refresh(&files.library(), Path::new("없음")).unwrap());
        put("c.MD", &script("ccccccccccc", "2026-12-04 "));
        allow(0o000);
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap() && lib.find("ccccccccccc").is_none());
        for _ in 0..3 { assert!(!lib.refresh(&files.library(), Path::new("없음")).unwrap(), "읽을 수 없는 파일이 그대로면 바뀐 것이 없다"); }
        allow(0o600);
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap() && lib.find("ccccccccccc").is_some());
        files.remove_dir_all(&files.library().join("폴더.md")).unwrap();

        files.remove_file(&files.library().join("b.md")).unwrap();
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap());
        assert!(lib.find("bbbbbbbbbbb").is_none());

        // Searching over several threads keeps the order of the list. A transcript deleted after listing is left out
        for n in 10..60 { put(&format!("n{n}.md"), &script(&format!("{n}{n}{n}{n}{n}x"), &format!("2026-11-{n}"))); }
        assert!(lib.refresh(&files.library(), Path::new("없음")).unwrap());
        let list = lib.list().to_vec();
        files.remove_file(&files.library().join("n33.md")).unwrap();
        let found: Vec<String> = search(&list, "말", 1).iter().map(|j| j.str("title").unwrap().to_string()).collect();
        let expected: Vec<String> = list.iter().map(|e| e.script.title.clone()).filter(|t| !t.contains("3333333333x")).collect();
        assert!(found.len() > 32 && found == expected);
        assert!(list.iter().find(|e| e.script.title.contains("3333333333x")).unwrap().read().is_err());
        assert!(lib.refresh(Path::new("/없는/폴더"), Path::new("없음")).is_err());
    }
}
