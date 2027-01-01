//! Applies the macOS sandbox so that dev builds can't write outside `.dev/`.
//!
//! `files` guards our own code, but only this can stop writes that macOS makes for us and writes by programs we start.
//! The installed build doesn't include it.
use std::ffi::{c_char, c_int, CStr, CString};
use std::io;
use std::path::Path;
use std::sync::OnceLock;

extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
}

/// Once applied it lasts until the program exits, and programs started from here inherit it.
pub fn only_write_in(dev: &Path) -> io::Result<()> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(|| {
        // If our parent already has this sandbox, it can't be applied again. Keep the inherited one
        if std::env::var_os(INHERITED).is_some_and(|v| v == dev.as_os_str()) && outside_is_blocked(dev) { return Ok(()); }
        let dev_text = dev.to_str().filter(|s| !s.contains(['"', '\\'])).ok_or("the project folder name has a character that can’t be used")?;
        // Leave macOS's temp area (/private/var/folders) writable. GPU work and the UI fail without it
        let profile = format!("(version 1)(allow default)(deny user-preference-write)\
            (deny file-write* (subpath \"/Users\") (subpath \"/Volumes\") (subpath \"/Applications\") (subpath \"/private/tmp\"))\
            (allow file-write* (subpath \"{dev_text}\"))");
        let profile = CString::new(profile).map_err(|e| e.to_string())?;
        let mut error = std::ptr::null_mut();
        // SAFETY: profile outlives the call, and the error string is read before it is freed with sandbox_free_error
        unsafe {
            if sandbox_init(profile.as_ptr(), 0, &mut error) != 0 {
                let why = if error.is_null() { String::new() } else { CStr::from_ptr(error).to_string_lossy().into_owned() };
                if !error.is_null() { sandbox_free_error(error); }
                return Err(format!("stopped, because the development sandbox couldn’t start: {why}"));
            }
        }
        std::env::set_var(INHERITED, dev);
        Ok(())
    }).clone().map_err(io::Error::other)
}

const INHERITED: &str = "YTS_GUARDED";

/// Anyone can set an environment variable, so check that writes are really blocked. If they aren't, delete the probe file right away.
fn outside_is_blocked(dev: &Path) -> bool {
    let Some(probe) = dev.parent().map(|p| p.join(format!(".yts-guard-{}", std::process::id()))) else { return false };
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => { let _ = std::fs::remove_file(&probe); false }
        Err(e) => e.kind() == io::ErrorKind::PermissionDenied,
    }
}
