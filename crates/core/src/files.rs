//! Decides where files live and does all writing and deleting.
//!
//! Any code that changes files must go through here. A path outside the allowed folders is refused before anything is written.
//! Without the `installed` feature, the only allowed folder is the project's `.dev/`, so development never touches the user's own files.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use crate::json::{obj, Json};

#[derive(Clone, Debug)]
pub struct Files {
    /// Folders we may write to, with all symlinks resolved.
    allowed: Vec<PathBuf>,
    data: PathBuf,
    /// The first is the library. The old or new folder follows it only while the library is being moved. Clones share this list
    library: Arc<RwLock<Vec<PathBuf>>>,
    /// Folder where Claude Code reads skills. We write only to our own skill folder inside it
    skills: PathBuf,
    trash: Trash,
}

#[derive(Clone, Debug)]
enum Trash {
    #[cfg_attr(feature = "installed", allow(dead_code))]
    Folder(PathBuf),
    #[cfg(feature = "installed")]
    Mac,
}

/// Library folder chosen by the user. Only the worker writes this setting
fn chosen(data: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(data.join("library.json")).ok()?;
    Json::parse(&text).ok()?.str("path").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Whether files in the folder can be moved or deleted. If not, the error says permission denied or read-only.
pub fn can_change(folder: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" { fn access(path: *const std::ffi::c_char, mode: i32) -> i32; }
    const W_OK: i32 = 2;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: only reads a null-terminated string
    if unsafe { access(path.as_ptr(), W_OK) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The `.app` this program runs from, if it runs from one.
pub fn running_app() -> Option<PathBuf> {
    let app = std::env::current_exe().ok()?.canonicalize().ok()?.ancestors().nth(3)?.to_path_buf();
    app.extension().is_some_and(|e| e == "app").then_some(app)
}

fn denied(path: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("stopped, because this is outside the allowed folders ({why}): {}", path.display()))
}

/// Creates the default library folder only once. If it goes missing later, that is reported instead of creating it again.
fn make_library_once(data: &Path, library: &Path) -> io::Result<()> {
    let made = data.join("library.made");
    if made.is_file() { return Ok(()); }
    fs::create_dir_all(library)?;
    fs::write(made, "")
}

impl Files {
    /// Locations for development. With `YTS_SANDBOX=name`, writes only inside `.dev/sandbox/name/`.
    #[cfg(not(feature = "installed"))]
    pub fn open() -> io::Result<Files> {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev").canonicalize()?;
        crate::guard::only_write_in(&dev)?;
        match std::env::var("YTS_SANDBOX") {
            Ok(name) => Files::sandbox(&dev, &name),
            Err(_) => Files::dev(dev),
        }
    }

    #[cfg(feature = "installed")]
    pub fn open() -> io::Result<Files> {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
        let home = home.ok_or_else(|| io::Error::other("can’t find the home folder"))?;
        let data = home.join("Library/Application Support/Parrot");
        fs::create_dir_all(&data)?;
        let library = match chosen(&data) {
            Some(path) => path,
            None => { let path = home.join(".parrot"); make_library_once(&data, &path)?; path }
        };
        Ok(Files { allowed: vec![data.canonicalize()?], data, library: Arc::new(RwLock::new(vec![library])), skills: home.join(".claude/skills"), trash: Trash::Mac })
    }

    #[cfg(not(feature = "installed"))]
    pub fn sandbox(dev: &Path, name: &str) -> io::Result<Files> {
        let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !plain { return Err(denied(Path::new(name), "bad sandbox name")); }
        let root = Files::dev(dev.to_path_buf())?;
        let root = root.create_dir(&dev.join("sandbox").join(name))?;
        Files::dev(root)
    }

    #[cfg(not(feature = "installed"))]
    fn dev(root: PathBuf) -> io::Result<Files> {
        let files = Files {
            data: root.join("data"),
            library: Arc::new(RwLock::new(vec![chosen(&root.join("data")).unwrap_or_else(|| root.join("library"))])),
            skills: root.join("claude/skills"),
            trash: Trash::Folder(root.join("trash")),
            allowed: vec![root],
        };
        files.create_dir(&files.data)?;
        // If the folder the user chose is missing, report it instead of creating a new one
        if chosen(&files.data).is_none() { make_library_once(&files.data, &files.library())?; }
        Ok(files)
    }

    pub fn data(&self) -> &Path { &self.data }
    pub fn library(&self) -> PathBuf { self.libraries()[0].clone() }

    /// The current library path, which another program may have changed in the meantime
    pub fn chosen_library(&self) -> PathBuf { chosen(&self.data).unwrap_or_else(|| self.library()) }

    pub fn skills(&self) -> &Path { &self.skills }

    /// Whether this is our skill folder, the only place the installed build may write besides the data folder and the library.
    fn is_our_skill(&self, real: &Path) -> bool {
        // If the folder doesn't exist yet, resolve symlinks for the part that does
        let there = self.skills.ancestors().find_map(|a| Some((a, a.canonicalize().ok()?)));
        let skills = there.map_or(self.skills.clone(), |(a, real)| self.skills.strip_prefix(a).map_or(real.clone(), |rest| real.join(rest)));
        real.starts_with(skills.join(crate::skill::NAME))
    }

    fn libraries(&self) -> Vec<PathBuf> { self.library.read().unwrap_or_else(PoisonError::into_inner).clone() }

    /// Checks that a folder can be the library, and allows writing in it during the move.
    pub fn open_library(&self, path: &Path) -> io::Result<PathBuf> {
        let real = path.canonicalize()?;
        // Dev builds can only choose a folder inside the project's .dev/
        #[cfg(not(feature = "installed"))]
        self.real(&real, true)?;
        let data = self.data.canonicalize()?;
        if !path.is_absolute() || !real.is_dir() || real.starts_with(&data) || data.starts_with(&real) { return Err(denied(path, "can’t be the library folder")); }
        self.library.write().unwrap_or_else(PoisonError::into_inner).push(real.clone());
        // Try a real write to be sure
        let test = real.join(format!(".yts-{}.test", std::process::id()));
        if let Err(e) = self.write(&test, b"").and_then(|()| self.remove_file(&test)) { self.close_others(); return Err(e); }
        Ok(real)
    }

    /// Makes an opened folder the library and remembers it. The old folder stays writable until `close_others` is called.
    pub fn use_library(&self, real: &Path) -> io::Result<()> {
        self.write(&self.data.join("library.json"), format!("{}\n", obj([("path", real.to_string_lossy().into_owned().into())])).as_bytes())?;
        let mut all = self.library.write().unwrap_or_else(PoisonError::into_inner);
        all.retain(|p| p != real);
        all.insert(0, real.to_path_buf());
        Ok(())
    }

    pub fn close_others(&self) { self.library.write().unwrap_or_else(PoisonError::into_inner).truncate(1); }

    /// Returns the path with symlinks resolved, or an error if it is outside the allowed folders.
    /// Without `follow`, a symlink in the last position means the link itself.
    fn real(&self, path: &Path, follow: bool) -> io::Result<PathBuf> {
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(denied(path, "'..' or a relative path"));
        }
        let mut rest = Vec::new();
        let mut base = path;
        if !follow {
            rest.push(base.file_name().ok_or_else(|| denied(path, "no name"))?);
            base = base.parent().unwrap_or(base);
        }
        // Walk up to the part that exists and resolve it. A broken symlink counts as existing, so it becomes an error.
        while base.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            rest.push(base.file_name().ok_or_else(|| denied(path, "no name"))?);
            base = base.parent().unwrap_or(base);
        }
        let mut real = base.canonicalize()?;
        real.extend(rest.iter().rev());
        // Changes must be inside an allowed folder, so the folder itself can't be deleted or moved
        let within = |a: &Path| real.starts_with(a) && (follow || real != *a);
        let inside = self.allowed.iter().any(|a| within(a))
            || cfg!(feature = "installed") && self.libraries().iter().any(|a| a.canonicalize().is_ok_and(|a| within(&a)))
            || cfg!(feature = "installed") && self.is_our_skill(&real);
        if inside { Ok(real) } else { Err(denied(path, "another folder")) }
    }

    pub fn create_dir(&self, path: &Path) -> io::Result<PathBuf> {
        let real = self.real(path, true)?;
        fs::create_dir_all(&real)?;
        Ok(real)
    }

    /// Writes to a temp file, then swaps it in. If interrupted, either the old or the new file is left whole.
    pub fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let real = self.real(path, false)?;
        let dir = real.parent().ok_or_else(|| denied(path, "no folder"))?;
        let temp = dir.join(format!(".yts-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let done = (|| {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&temp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            fs::rename(&temp, &real)?;
            File::open(dir)?.sync_all()
        })();
        if done.is_err() { let _ = fs::remove_file(&temp); }
        done
    }

    /// Opens a file for appending.
    pub fn append(&self, path: &Path) -> io::Result<File> {
        OpenOptions::new().append(true).create(true).open(self.real(path, true)?)
    }

    /// A path for another program to write to. Checks that it is inside the allowed folders and returns the resolved path.
    pub fn for_others(&self, path: &Path) -> io::Result<PathBuf> { self.real(path, false) }

    /// Free space here, in bytes
    pub fn free_space(&self, path: &Path) -> io::Result<u64> {
        // Lets dev builds pretend the disk is full
        #[cfg(not(feature = "installed"))]
        if let Some(n) = std::env::var("YTS_FREE").ok().and_then(|v| v.parse().ok()) { return Ok(n); }
        use std::os::unix::ffi::OsStrExt;
        // struct statvfs from sys/statvfs.h
        #[repr(C)]
        #[derive(Default)]
        struct Statvfs { bsize: u64, frsize: u64, blocks: u32, bfree: u32, bavail: u32, files: u32, ffree: u32, favail: u32, fsid: u64, flag: u64, namemax: u64 }
        extern "C" { fn statvfs(path: *const std::ffi::c_char, buf: *mut Statvfs) -> i32; }
        let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let mut s = Statvfs::default();
        // SAFETY: Statvfs has the same layout as struct statvfs on macOS
        if unsafe { statvfs(c.as_ptr(), &mut s) } != 0 { return Err(io::Error::last_os_error()); }
        Ok(s.frsize * u64::from(s.bavail))
    }

    pub fn make_executable(&self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(self.real(path, true)?, fs::Permissions::from_mode(0o755))
    }

    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(self.real(from, false)?, self.real(to, false)?)
    }

    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(self.real(path, false)?)
    }

    pub fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir_all(self.real(path, false)?)
    }

    /// Swaps the running app with a new one in a single step, so there is never a moment without an app. The old one ends up at `fresh`.
    /// This is the only change made outside the allowed folders, so it accepts nothing but the app this program runs from.
    pub fn swap_app(&self, fresh: &Path, app: &Path) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        extern "C" { fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32; }
        const RENAME_SWAP: u32 = 2;
        let fresh = self.real(fresh, false)?;
        if running_app().as_deref() != Some(app) { return Err(denied(app, "not this app")); }
        let (from, to) = (std::ffi::CString::new(fresh.as_os_str().as_bytes())?, std::ffi::CString::new(app.as_os_str().as_bytes())?);
        // SAFETY: only reads two null-terminated strings
        if unsafe { renamex_np(from.as_ptr(), to.as_ptr(), RENAME_SWAP) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    /// Moves to the Trash. Dev builds use `.dev/trash/`, and the macOS trash command isn't even compiled in.
    pub fn trash(&self, path: &Path) -> io::Result<()> {
        let real = self.real(path, false)?;
        real.symlink_metadata()?;
        // The macOS trash command doesn't say why it failed, so check first
        can_change(real.parent().unwrap_or(&real))?;
        match &self.trash {
            Trash::Folder(dir) => {
                let dir = self.create_dir(dir)?;
                let stem = real.file_stem().unwrap_or_default().to_string_lossy();
                let ext = real.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                let mut to = dir.join(real.file_name().unwrap_or_default());
                let mut n = 2;
                while to.symlink_metadata().is_ok() {
                    to = dir.join(format!("{stem} {n}{ext}"));
                    n += 1;
                }
                fs::rename(real, to)
            }
            #[cfg(feature = "installed")]
            Trash::Mac => {
                let status = std::process::Command::new("/usr/bin/trash").arg(&real).status()?;
                if status.success() { Ok(()) } else { Err(io::Error::other("couldn’t move to the Trash")) }
            }
        }
    }
}

#[cfg(all(test, not(feature = "installed")))]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn dev() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev").canonicalize().unwrap() }

    /// Gives each test a new, empty folder.
    pub(crate) fn fresh(name: &str) -> Files {
        let all = Files::dev(dev()).unwrap();
        let dir = dev().join("sandbox").join(name);
        if dir.exists() { all.remove_dir_all(&dir).unwrap(); }
        Files::sandbox(&dev(), name).unwrap()
    }

    fn assert_denied<T>(r: io::Result<T>) {
        assert_eq!(r.err().map(|e| e.kind()), Some(io::ErrorKind::PermissionDenied));
    }

    #[test]
    fn writes_inside_and_replaces() {
        let f = fresh("files-write");
        let p = f.library().join("뇌의 미래 🧠.md");
        f.write(&p, b"1").unwrap();
        f.write(&p, "둘".as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "둘");
        assert_eq!(fs::read_dir(f.library()).unwrap().count(), 1, "임시 파일이 남지 않는다");
    }

    #[test]
    fn a_library_that_went_missing_is_not_made_again() {
        let f = fresh("files-library");
        assert!(f.library().is_dir(), "처음에는 만든다");
        fs::remove_dir(f.library()).unwrap();
        assert!(!Files::sandbox(&dev(), "files-library").unwrap().library().exists());
    }

    #[test]
    fn a_folder_that_cannot_change_is_told_apart() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh("files-locked").library().to_path_buf();
        can_change(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let locked = can_change(&dir);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_denied(locked);
    }

    #[test]
    fn every_change_outside_is_stopped() {
        let f = fresh("files-outside");
        let inside = f.library().join("a.md");
        f.write(&inside, b"a").unwrap();
        // Use another test sandbox as "outside". Even if the check fails, it is still in .dev/, so nothing is harmed.
        let other = fresh("files-outside-target");
        let victim = other.library().join("소중한 파일.md");
        other.write(&victim, b"keep").unwrap();
        let link = f.library().join("바로 가기");
        symlink(other.library(), &link).unwrap();
        let dotted = f.library().join("../../files-outside-target/library/소중한 파일.md");
        let sneaky = link.join("소중한 파일.md");
        for bad in [&victim, &dotted, &sneaky, Path::new("상대/자리.md"), Path::new("/etc/hosts")] {
            assert_denied(f.write(bad, b"x"));
            assert_denied(f.append(bad));
            assert_denied(f.create_dir(bad));
            assert_denied(f.remove_file(bad));
            assert_denied(f.remove_dir_all(bad));
            assert_denied(f.trash(bad));
            assert_denied(f.make_executable(bad));
            assert_denied(f.rename(bad, &f.library().join("b.md")));
            assert_denied(f.rename(&inside, bad));
        }
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        assert_eq!(fs::read(&inside).unwrap(), b"a");
    }

    #[test]
    fn link_to_a_file_outside_is_never_written_through() {
        let f = fresh("files-link");
        let other = fresh("files-link-target");
        let victim = other.library().join("v.md");
        other.write(&victim, b"keep").unwrap();
        let link = f.library().join("l.md");
        symlink(&victim, &link).unwrap();
        assert_denied(f.append(&link));
        f.write(&link, b"new").unwrap(); // replaces the link itself with a new file
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        let broken = f.library().join("broken.md");
        symlink(other.library().join("없는 파일"), &broken).unwrap();
        assert!(f.append(&broken).is_err());
        assert!(!other.library().join("없는 파일").exists());
    }

    #[test]
    fn allowed_folder_itself_cannot_be_removed() {
        let f = fresh("files-root");
        let root = f.library().parent().unwrap().to_path_buf();
        assert_denied(f.remove_dir_all(&root));
        assert_denied(f.trash(&root));
        assert!(root.exists());
    }

    #[test]
    fn trash_keeps_everything_in_dev() {
        let f = fresh("files-trash");
        let p = f.library().join("강연.md");
        for text in ["하나", "둘", "셋"] {
            f.write(&p, text.as_bytes()).unwrap();
            f.trash(&p).unwrap();
            assert!(!p.exists());
        }
        let dir = f.library().parent().unwrap().join("trash");
        for (name, text) in [("강연.md", "하나"), ("강연 2.md", "둘"), ("강연 3.md", "셋")] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), text);
        }
        assert_eq!(f.trash(&p).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// Writes that bypass our code, and writes by programs started from here, are blocked too.
    #[test]
    fn nothing_we_start_can_write_outside() {
        crate::guard::only_write_in(&dev()).unwrap();
        crate::guard::only_write_in(&dev()).unwrap();
        let outside = dev().parent().unwrap().join(format!("막혀야 하는 파일 {}", std::process::id()));
        assert_denied(fs::write(&outside, b"x"));
        assert!(!std::process::Command::new("/usr/bin/touch").arg(&outside).stderr(std::process::Stdio::null()).status().unwrap().success());
        assert!(!outside.exists());
        let inside = fresh("files-guard").library().join("a.md");
        assert!(std::process::Command::new("/usr/bin/touch").arg(&inside).status().unwrap().success());
    }

    #[test]
    fn sandbox_name_cannot_escape() {
        for bad in ["", "..", "a/b", "../x", "/tmp"] { assert_denied(Files::sandbox(&dev(), bad)); }
    }
}
