//! The library: scans the folder, trashes, restores and renames transcripts, and moves the folder.
use super::{Hub, Inside, Trashed, Which};
use crate::fail::{fail, Fail, Why};
use crate::library::Entry;
use crate::text::Para;
use crate::work::redo_mark;
use crate::youtube::Video;
use std::path::{Path, PathBuf};
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};
use parrot_core::log::{request_id, Level};

impl Hub {
    /// Rescans the folder, then returns the state.
    pub(super) fn library(&self) -> Result<MutexGuard<'_, Inside>, Fail> {
        let mut s = self.lock();
        let changed = match self.refresh(&mut s) {
            Ok(changed) => changed | std::mem::take(&mut s.lost) | self.bring_back(&mut s),
            Err(e) => {
                if !std::mem::replace(&mut s.lost, true) {
                    self.log.write(Level::Warn, "library.missing", &request_id()?, obj([("detail", e.to_string().into())]));
                    s.tell_library();
                }
                return fail(Why::NoLibrary, e);
            }
        };
        if changed { s.tell_library(); }
        Ok(s)
    }

    /// Where transcripts are set aside while the library folder is missing or not writable
    pub(super) fn aside(&self) -> PathBuf { self.files.data().join("unsaved") }

    pub(super) fn refresh(&self, s: &mut Inside) -> std::io::Result<bool> { s.library.refresh(&self.files.library(), &self.aside()) }

    /// Like `library`, but if the folder is missing and there are set-aside transcripts, shows those.
    pub(super) fn shelf(&self) -> Result<MutexGuard<'_, Inside>, Fail> {
        match self.library() {
            Err(e) => { let s = self.lock(); if s.library.inside(&self.aside()).is_empty() { Err(e) } else { Ok(s) } }
            s => s,
        }
    }

    /// Like `library`, but falls back to the last known state if the folder can't be found.
    pub(super) fn library_or_last(&self) -> MutexGuard<'_, Inside> { self.library().unwrap_or_else(|_| self.lock()) }

    /// Whether to show the notice that the library folder is missing or not writable
    pub(super) fn is_lost(&self, s: &Inside) -> bool { s.lost || s.library.inside(&self.aside()).iter().any(|e| e.script.id.is_some()) }

    /// Moves set-aside transcripts into the library once the folder is back. `true` if any were moved
    fn bring_back(&self, s: &mut Inside) -> bool {
        let mut moved = 0;
        let mut failed = None;
        for e in s.library.inside(&self.aside()) {
            let Some(id) = e.script.id.clone() else { continue };
            let video = Video { id: id.clone(), title: e.script.title.clone(), channel: String::new(), seconds: 0.0, uploaded: String::new() };
            let old = newest_in(s, &self.files.library(), &id);
            let mark = redo_mark(&self.aside(), &id);
            let done = if old.is_some() && !mark.is_file() {
                // Transcribed without knowing it already existed, because the folder was missing. Keep the old text, which the user may have edited, and trash the new one
                self.files.trash(&e.path)
            } else {
                std::fs::read_to_string(&e.path)
                    .and_then(|text| crate::script::save(&self.files, &self.files.library(), &video, &text, old.as_deref()))
                    .and_then(|_| self.files.remove_file(&e.path))
            };
            let done = done.and_then(|()| if mark.is_file() { self.files.remove_file(&mark) } else { Ok(()) });
            match done { Ok(()) => moved += 1, Err(e) => failed = Some(e) }
        }
        // Log it once, not on every scan while the folder is unusable
        if let Some(e) = failed.as_ref().filter(|_| !s.stuck) {
            self.log.write(Level::Warn, "library.missing", &request_id().unwrap_or_default(), obj([("detail", e.to_string().into())]));
        }
        s.stuck = failed.is_some();
        if moved > 0 {
            self.log.write(Level::Info, "library.returned", &request_id().unwrap_or_default(), obj([("scripts", moved.into())]));
            let _ = self.refresh(s);
        }
        moved > 0
    }

    pub(super) fn list_scripts(&self, limit: usize) -> Result<Json, Fail> {
        let s = self.shelf()?;
        // The app asks for 0 items every 2 seconds just to notice folder changes. `take` avoids copying the list then
        let list: Vec<Entry> = s.library.list().iter().take(limit).cloned().collect();
        let (total, lost) = (s.library.list().len(), self.is_lost(&s));
        drop(s);
        let scripts: Vec<Json> = list.iter().map(|e| with_place(e, &self.files)).collect();
        Ok(obj([("lost", lost.into()), ("total", total.into()), ("scripts", scripts.into())]))
    }

    /// `places` is how many matches to return per video
    pub(super) fn search_scripts(&self, query: &str, places: usize, limit: usize) -> Result<Json, Fail> {
        let begin = Instant::now();
        let needle = crate::search::fold(query);
        let s = self.shelf()?;
        let (list, lost) = (s.library.list().to_vec(), self.is_lost(&s));
        drop(s);
        // Release the lock before reading files, so other requests don't wait
        let found = crate::library::search(&list, &needle, places);
        // Log only the length and the counts, never the search text
        self.log.write(Level::Info, "search.finished", &request_id()?, obj([("chars", needle.chars().count().into()), ("found", found.len().into()), ("durationMs", (begin.elapsed().as_millis() as u64).into())]));
        Ok(obj([("lost", lost.into()), ("total", found.len().into()), ("scripts", found.into_iter().take(limit).collect::<Vec<_>>().into())]))
    }

    pub(super) fn read_script(&self, which: Which) -> Result<Json, Fail> {
        // A scan drops unreadable files from the list. Remember the entry first, to tell unreadable from gone
        let known = self.lock().script(which);
        // Only read files that are in the list
        let entry = match which { Which::Path(_) => self.shelf()?.script(which), Which::Id(id) => self.script_of(id).1 };
        let Some(entry) = entry else {
            return match known { Some(k) if crate::script::is_broken(&k.path) => self.bad_file(&k, "left out of the list"), _ => fail(Why::NotFound, "not in the library") };
        };
        // Deleted since the scan means not found. If it exists but can't be read, report that separately
        let script = match entry.read() {
            Ok(s) if s.paras.is_empty() && crate::script::is_broken(&entry.path) => return self.bad_file(&entry, "garbled text"),
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return fail(Why::NotFound, e),
            Err(e) => return self.bad_file(&entry, e),
        };
        self.log.write(Level::Info, "script.read", &request_id()?, obj([("videoId", entry.script.id.clone().into())]));
        let Json::Obj(mut items) = entry.to_json() else { return Ok(Json::Null) };
        items.push(("paragraphs".into(), script.paras.iter().map(Para::to_json).collect::<Vec<_>>().into()));
        Ok(Json::Obj(items))
    }

    /// The transcript file exists but can't be read
    fn bad_file(&self, entry: &Entry, detail: impl std::fmt::Display) -> Result<Json, Fail> {
        self.log.write(Level::Warn, "script.unreadable", &request_id()?, obj([("videoId", entry.script.id.clone().into()), ("detail", detail.to_string().into())]));
        fail(Why::BadFile, detail)
    }

    /// This video's transcript, including one set aside while the library folder is missing.
    pub(super) fn script_of(&self, id: &str) -> (MutexGuard<'_, Inside>, Option<Entry>) {
        let s = self.library_or_last();
        let found = s.library.find(id);
        (s, found)
    }

    pub(super) fn trash(&self, which: Which) -> Result<Json, Fail> {
        let mut s = self.shelf()?;
        let Some(entry) = s.script(which) else { return fail(Why::NotFound, "not in the library") };
        let bytes = std::fs::read(&entry.path)?;
        self.files.trash(&entry.path).or_else(locked)?;
        let undo = s.trashed.last().map_or(1, |t| t.undo + 1);
        s.trashed.push(Trashed { undo, path: entry.path.clone(), bytes });
        if s.trashed.len() > 20 { s.trashed.remove(0); }
        self.log.write(Level::Info, "script.trashed", &request_id()?, obj([("videoId", entry.script.id.clone().into())]));
        let _ = self.refresh(&mut s);
        s.tell_library();
        Ok(obj([("undo", undo.into()), ("title", entry.script.title.as_str().into())]))
    }

    /// Changes the title and the file name to match. Takes `saving` first, so it can't collide with a transcript being saved.
    pub(super) fn rename(&self, which: Which, title: &str) -> Result<Json, Fail> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut s = self.shelf()?;
        let Some(entry) = s.script(which) else { return fail(Why::NotFound, "not in the library") };
        let Ok(text) = String::from_utf8(std::fs::read(&entry.path)?) else { return fail(Why::BadRequest, "not a readable text file") };
        let Some((text, title)) = crate::script::retitle(&text, title) else { return fail(Why::BadRequest, "empty title") };
        let to = crate::script::place_for(&entry.path, &title)?;
        self.files.write(&entry.path, text.as_bytes()).or_else(locked)?;
        // Keep the modified time so the list order doesn't change, plus 1 ms so the change is still noticed
        self.files.append(&entry.path)?.set_modified(entry.modified + Duration::from_millis(1))?;
        if to != entry.path { self.files.rename(&entry.path, &to).or_else(locked)?; }
        self.log.write(Level::Info, "script.renamed", &request_id()?, obj([("videoId", entry.script.id.clone().into())]));
        let _ = self.refresh(&mut s);
        s.tell_library();
        Ok(obj([("title", title.into()), ("path", to.to_string_lossy().into_owned().into())]))
    }

    pub(super) fn restore(&self, undo: u64) -> Result<Json, Fail> {
        let mut s = match self.library() {
            Ok(s) => s,
            // Set-aside transcripts can be restored without the library folder
            Err(e) => {
                let s = self.lock();
                if !s.trashed.iter().any(|t| t.undo == undo && t.path.starts_with(self.aside())) { return Err(e); }
                s
            }
        };
        let Some(at) = s.trashed.iter().position(|t| t.undo == undo && t.path.symlink_metadata().is_err()) else { return fail(Why::NotFound, "nothing to undo") };
        self.files.write(&s.trashed[at].path, &s.trashed[at].bytes).or_else(locked)?;
        s.trashed.remove(at);
        self.log.write(Level::Info, "script.restored", &request_id()?, obj([]));
        let _ = self.refresh(&mut s);
        s.tell_library();
        Ok(Json::Null)
    }

    /// Changes the library folder. With `take`, moves the current transcripts too. Everything is copied before switching and only then removed from the old folder, so no failure can lose a file.
    pub(super) fn move_library(&self, path: &str, take: bool) -> Result<Json, Fail> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.files.library();
        // Nothing to move if the current library is gone
        let here = self.library().is_ok();
        let take = take && here;
        let new = self.files.open_library(Path::new(path)).or_else(|e| fail(Why::BadFolder, e))?;
        if old.canonicalize().is_ok_and(|o| o == new) {
            self.files.close_others();
            return Ok(obj([("moved", 0u64.into()), ("left", 0u64.into())]));
        }
        let mine = |s: &Inside| -> Vec<PathBuf> { s.library.files().into_iter().filter(|f| f.parent() == Some(old.as_path())).collect() };
        let mut made: Vec<Copied> = Vec::new();
        let mut done = Ok(());
        if take {
            // This can take long, so copy without the lock and keep answering other requests
            let from = { let mut s = self.lock(); s.moving = true; mine(&s) };
            done = from.iter().try_for_each(|f| self.copy_script(f, &new, &mut made));
        }
        let mut s = self.lock();
        s.moving = false;
        // Catch up with files edited, deleted or added during the copy
        if take && done.is_ok() && self.refresh(&mut s).is_ok() {
            made.retain(|c| {
                let keep = c.is_same();
                if !keep && c.fresh { let _ = self.files.remove_file(&c.to); }
                keep
            });
            let rest: Vec<PathBuf> = mine(&s).into_iter().filter(|f| made.iter().all(|c| c.from != *f)).collect();
            done = rest.iter().try_for_each(|f| self.copy_script(f, &new, &mut made));
        }
        if let Err(e) = done.and_then(|()| self.files.use_library(&new)) {
            for c in made.iter().filter(|c| c.fresh) { let _ = self.files.remove_file(&c.to); }
            self.files.close_others();
            return Err(e.into());
        }
        let mut left = 0u64;
        for c in &made {
            s.library.moved(&c.from, &c.to);
            // If the user edited it meanwhile, keep the old file too
            if !c.is_same() || self.files.remove_file(&c.from).is_err() {
                left += 1;
                self.log.write(Level::Warn, "library.left", &request_id()?, obj([]));
            }
        }
        self.files.close_others();
        for t in &mut s.trashed { if let Some(name) = t.path.file_name() { t.path = new.join(name); } }
        s.lost = false;
        self.log.write(Level::Info, "library.moved", &request_id()?, obj([("scripts", made.len().into())]));
        let _ = self.refresh(&mut s);
        self.bring_back(&mut s);
        s.tell_library();
        self.tell_setup(&s);
        Ok(obj([("moved", made.len().into()), ("left", left.into())]))
    }

    /// Copies one transcript to the new folder and adds it to `made`
    fn copy_script(&self, from: &Path, new: &Path, made: &mut Vec<Copied>) -> std::io::Result<()> {
        match crate::library::copy_into(&self.files, from, new, &|p| made.iter().any(|c| c.to == p)) {
            Ok((to, fresh)) => { made.push(Copied { from: from.to_path_buf(), to, fresh }); Ok(()) }
            // Deleted meanwhile: nothing to move
            Err(_) if from.symlink_metadata().is_err() => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// A transcript copied to the new folder
struct Copied {
    from: PathBuf,
    to: PathBuf,
    /// Created by this move. `false` if an identical file was already there and is used instead
    fresh: bool,
}

impl Copied {
    fn is_same(&self) -> bool { matches!((std::fs::read(&self.from), std::fs::read(&self.to)), (Ok(a), Ok(b)) if a == b) }
}

/// This video's transcript in that folder. The last modified one if there are several
pub(super) fn newest_in(s: &Inside, folder: &Path, id: &str) -> Option<PathBuf> {
    s.library.inside(folder).into_iter().filter(|e| e.script.id.as_deref() == Some(id)).max_by_key(|e| e.modified).map(|e| e.path)
}

pub(super) fn done(entry: &Entry, files: &Files) -> Json { obj([("state", "done".into()), ("video", with_place(entry, files))]) }

/// Adds `unsaved` when the transcript was set aside because the library folder is missing.
pub(super) fn with_place(entry: &Entry, files: &Files) -> Json {
    let Json::Obj(mut items) = entry.to_json() else { return Json::Null };
    if entry.path.starts_with(files.data()) { items.push(("unsaved".into(), true.into())); }
    Json::Obj(items)
}

/// If the library folder isn't writable, says that this is why the file couldn't be changed
fn locked<T>(e: std::io::Error) -> Result<T, Fail> {
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
    if matches!(e.kind(), PermissionDenied | ReadOnlyFilesystem) { fail(Why::Locked, e) } else { Err(e.into()) }
}
