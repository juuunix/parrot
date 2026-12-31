//! Connection to Claude Code. Adds and removes a single skill folder and never touches the user's existing settings.
use crate::settings::Settings;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use parrot_core::files::Files;
use parrot_core::hash::sha256;
use parrot_core::json::{obj, Json};
use parrot_core::skill;

/// Hash of the file written when connecting. Without it, the folder is not treated as ours
const MADE: &str = "skill";
/// Inode of the folder we made. Tells it apart from a folder the user made with the same name after deleting ours
const FOLDER: &str = "skillFolder";
/// Hash of the content the user answered "later" to. We don't ask again about the same content
const LATER: &str = "skillLater";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Off,
    On,
    /// A folder with the same name exists, but this app didn't make it
    Taken,
}

pub struct Connection<'a> { pub files: &'a Files, pub settings: &'a Settings, pub parrot: PathBuf }

fn mark(text: &[u8]) -> String { sha256(text).unwrap_or_default() }

impl Connection<'_> {
    fn dir(&self) -> PathBuf { self.files.skills().join(skill::NAME) }
    fn file(&self) -> PathBuf { self.dir().join("SKILL.md") }
    fn fresh(&self) -> String { skill::text(&self.parrot, &self.files.chosen_library()) }
    fn made(&self) -> Option<String> { self.settings.get(MADE).and_then(|j| j.as_str().map(str::to_string)) }

    pub fn state(&self) -> State {
        let gone = self.dir().symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
        if gone {
            // The user deleted the folder. Forget it, so a folder they make later with the same name isn't taken for ours
            if self.made().is_some() { self.forget(); }
            return State::Off;
        }
        let real = self.dir().symlink_metadata().is_ok_and(|m| m.is_dir());
        // Even if it isn't the recorded folder, it is ours when the content is exactly what we wrote
        let ours = || self.settings.get(FOLDER).is_none_or(|n| n == Json::Null || Some(n) == self.number()) || self.untouched();
        if real && self.made().is_some() && self.file().is_file() && ours() { State::On } else { State::Taken }
    }

    fn number(&self) -> Option<Json> { std::fs::symlink_metadata(self.dir()).ok().map(|m| m.ino().to_string().into()) }
    fn untouched(&self) -> bool { std::fs::read(self.file()).is_ok_and(|t| Some(mark(&t)) == self.made()) }
    fn forget(&self) { self.settings.set(MADE, Json::Null); self.settings.set(FOLDER, Json::Null); }

    /// Whether the user edited the file or put something else in the folder
    fn edited(&self) -> bool {
        let more = std::fs::read_dir(self.dir()).into_iter().flatten().flatten().any(|e| !["SKILL.md", ".DS_Store"].iter().any(|n| e.file_name() == *n));
        !self.untouched() || more
    }

    /// What the UI shows. `did` is what was just done
    pub fn view(&self, did: &str) -> Json {
        let (state, fresh) = (self.state(), self.fresh());
        let on = state == State::On;
        let new = mark(fresh.as_bytes());
        let stale = on && self.made().as_ref() != Some(&new);
        obj([("state", match state { State::Off => "off", State::On => "on", State::Taken => "taken" }.into()), ("did", did.into()),
            ("place", self.file().to_string_lossy().into_owned().into()), ("text", fresh.into()), ("mark", new.as_str().into()),
            ("edited", (on && self.edited()).into()), ("stale", stale.into()), ("ask", (stale && self.settings.get(LATER) != Some(new.into())).into()),
            ("now", if on { std::fs::read_to_string(self.file()).unwrap_or_default().into() } else { Json::Null })])
    }

    /// Creates the skill only if it is exactly what the user was shown. `seen` is the hash of that text.
    pub fn turn_on(&self, seen: &str) -> io::Result<()> {
        let text = self.fresh();
        if self.state() != State::Off || mark(text.as_bytes()) != seen { return Err(io::ErrorKind::AlreadyExists.into()); }
        // Record this first. If the app quit after creating the file but before recording it, we wouldn't know it as ours
        self.settings.set(MADE, seen.into());
        let done = self.files.create_dir(&self.dir()).and_then(|_| self.files.write(&self.file(), text.as_bytes()));
        if done.is_err() { let _ = self.files.remove_dir_all(&self.dir()); self.forget(); } else { self.settings.set(FOLDER, self.number().unwrap_or(Json::Null)); }
        done
    }

    pub fn turn_off(&self) -> io::Result<()> {
        if self.state() != State::On { return Ok(()); }
        self.files.trash(&self.dir())?;
        self.forget();
        Ok(())
    }

    /// Replaces the content with the new version. If the user edited the file, theirs goes to the Trash.
    pub fn renew(&self, seen: &str) -> io::Result<()> {
        let text = self.fresh();
        if self.state() != State::On || mark(text.as_bytes()) != seen { return Err(io::ErrorKind::NotFound.into()); }
        if !self.untouched() { self.files.trash(&self.file())?; }
        self.files.write(&self.file(), text.as_bytes())?;
        self.settings.set(MADE, seen.into());
        Ok(())
    }

    pub fn later(&self, seen: &str) { self.settings.set(LATER, seen.into()); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn everything(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten() {
            let p = e.unwrap().path();
            if p.is_dir() { all.push((p.clone(), Vec::new())); all.extend(everything(&p)); } else { all.push((p.clone(), std::fs::read(&p).unwrap())); }
        }
        all.sort();
        all
    }

    #[test]
    fn adds_and_removes_only_its_own_folder() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "connect").unwrap();
        let claude = files.skills().parent().unwrap().to_path_buf();
        let trash = files.data().parent().unwrap().join("trash");
        for old in [&claude, &trash] { if old.exists() { files.remove_dir_all(old).unwrap(); } }
        // The user's own settings and another skill
        files.create_dir(&files.skills().join("mine")).unwrap();
        files.write(&files.skills().join("mine/SKILL.md"), b"mine").unwrap();
        files.write(&claude.join("settings.json"), b"{}").unwrap();
        let before = everything(&claude);
        let settings = Settings::open(&files);
        settings.set(MADE, Json::Null);
        settings.set(LATER, Json::Null);
        settings.set(FOLDER, Json::Null);
        let at = |tool: &str| Connection { files: &files, settings: &settings, parrot: PathBuf::from(tool) };
        let c = at("/앱/parrot");
        let seen = |c: &Connection| c.view("").str("mark").unwrap().to_string();

        assert_eq!(c.state(), State::Off);
        assert!(c.turn_on("보여준 것과 다름").is_err());
        assert_eq!(everything(&claude), before, "보기만 하면 아무것도 생기지 않는다");
        c.turn_on(&seen(&c)).unwrap();
        assert_eq!(c.state(), State::On);
        assert_eq!(std::fs::read_to_string(c.file()).unwrap(), c.view("").str("text").unwrap());
        assert_eq!(everything(&claude).len(), before.len() + 2, "폴더 하나와 파일 하나만 생긴다");

        // When the app moves there is something to ask about; "later" leaves things as they are and stops the question
        let moved = at("/다른 앱/parrot");
        let yes = |c: &Connection, k: &str| c.view("").get(k) == Some(&Json::Bool(true));
        assert!(!yes(&c, "stale") && yes(&moved, "stale") && yes(&moved, "ask") && !yes(&moved, "edited"));
        moved.later(&seen(&moved));
        assert!(yes(&moved, "stale") && !yes(&moved, "ask") && std::fs::read_to_string(c.file()).unwrap().contains("/앱/parrot"));
        // Replacing a file the user edited leaves their version in the Trash
        files.write(&c.file(), "내가 고침 연결".as_bytes()).unwrap();
        assert!(yes(&moved, "edited"));
        moved.renew(&seen(&moved)).unwrap();
        assert!(!yes(&moved, "stale") && !yes(&moved, "edited"));
        assert!(everything(&trash).iter().any(|(_, t)| t == "내가 고침 연결".as_bytes()));

        moved.turn_off().unwrap();
        assert_eq!((moved.state(), everything(&claude)), (State::Off, before.clone()), "우리 폴더만 없어진다");

        // A folder or symlink the user made with the same name is left alone
        files.create_dir(&c.dir()).unwrap();
        files.write(&c.file(), b"user").unwrap();
        let theirs = everything(&claude);
        assert_eq!(c.state(), State::Taken);
        assert!(c.turn_on(&seen(&c)).is_err());
        c.turn_off().unwrap();
        assert_eq!(everything(&claude), theirs);
        files.remove_dir_all(&c.dir()).unwrap();
        std::os::unix::fs::symlink(files.skills().join("mine"), c.dir()).unwrap();
        settings.set(MADE, mark(b"mine").into());
        assert_eq!(c.state(), State::Taken, "바로 가기는 우리가 만든 것이 아니다");
        files.remove_file(&c.dir()).unwrap();

        // If the user deletes ours and makes a new one with the same name, it isn't ours
        c.turn_on(&seen(&c)).unwrap();
        files.remove_dir_all(&c.dir()).unwrap();
        assert_eq!(c.state(), State::Off);
        files.create_dir(&c.dir()).unwrap();
        files.write(&c.file(), b"user").unwrap();
        assert_eq!(c.state(), State::Taken);
        // The same holds if that happened while the app was closed
        files.remove_dir_all(&c.dir()).unwrap();
        c.turn_on(&seen(&c)).unwrap();
        files.rename(&c.dir(), &files.skills().join("옮겨 둠")).unwrap();
        files.create_dir(&c.dir()).unwrap();
        files.write(&c.file(), b"user").unwrap();
        assert_eq!(c.state(), State::Taken);
        c.turn_off().unwrap();
        assert_eq!(std::fs::read(c.file()).unwrap(), b"user");

        files.remove_dir_all(&c.dir()).unwrap();
        assert_eq!(c.state(), State::Off);
        c.turn_on(&seen(&c)).unwrap();
        // A folder made again with the same content (as when restored from a backup) is still ours
        files.rename(&c.dir(), &files.skills().join("앞의 것")).unwrap();
        files.create_dir(&c.dir()).unwrap();
        files.write(&c.file(), c.view("").str("text").unwrap().as_bytes()).unwrap();
        assert!(settings.get(FOLDER) != c.number() && c.state() == State::On);
        files.remove_dir_all(&files.skills().join("앞의 것")).unwrap();
    }
}
