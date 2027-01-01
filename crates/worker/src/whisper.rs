//! Calls whisper.cpp. All of the unsafe code for it is in this file.
use std::ffi::{c_char, c_int, CStr, CString};
use std::path::Path;
use std::ptr::NonNull;

#[repr(C)] struct RawModel { _p: [u8; 0] }
#[repr(C)] struct RawVad { _p: [u8; 0] }

extern "C" {
    fn yt_model_open(path: *const c_char) -> *mut RawModel;
    fn yt_vad_open(path: *const c_char) -> *mut RawVad;
    fn yt_transcribe(m: *mut RawModel, samples: *const f32, n: c_int, language: *const c_char) -> c_int;
    fn yt_language(m: *mut RawModel, samples: *const f32, n: c_int) -> *const c_char;
    fn whisper_free(m: *mut RawModel);
    fn whisper_full_n_segments(m: *mut RawModel) -> c_int;
    fn whisper_full_get_segment_t0(m: *mut RawModel, i: c_int) -> i64;
    fn whisper_full_get_segment_t1(m: *mut RawModel, i: c_int) -> i64;
    fn whisper_full_get_segment_text(m: *mut RawModel, i: c_int) -> *const c_char;
    fn whisper_vad_reset_state(v: *mut RawVad);
    fn whisper_vad_detect_speech_no_reset(v: *mut RawVad, samples: *const f32, n: c_int) -> bool;
    fn whisper_vad_n_probs(v: *mut RawVad) -> c_int;
    fn whisper_vad_probs(v: *mut RawVad) -> *const f32;
    fn whisper_vad_free(v: *mut RawVad);
}

fn c_path(path: &Path) -> Result<CString, String> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())
}

/// When it was said (in seconds) and the text
#[derive(Clone, Debug, PartialEq)]
pub struct Heard { pub start: f64, pub end: f64, pub text: String }

pub struct Model(NonNull<RawModel>);

impl Model {
    pub fn open(path: &Path) -> Result<Model, String> {
        let c = c_path(path)?;
        // SAFETY: c outlives the call. Returns null on failure.
        NonNull::new(unsafe { yt_model_open(c.as_ptr()) }).map(Model).ok_or_else(|| format!("couldn’t load the model: {}", path.display()))
    }

    pub fn language(&mut self, samples: &[f32]) -> Option<String> {
        // SAFETY: the length is that of the slice. The returned string is in a static table that lives as long as the program.
        let p = unsafe { yt_language(self.0.as_ptr(), samples.as_ptr(), samples.len() as c_int) };
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    pub fn transcribe(&mut self, samples: &[f32], language: &str) -> Result<Vec<Heard>, String> {
        let lang = CString::new(language).map_err(|e| e.to_string())?;
        let m = self.0.as_ptr();
        // SAFETY: the results stay valid until the next call, and &mut self prevents another call meanwhile.
        unsafe {
            let code = yt_transcribe(m, samples.as_ptr(), samples.len() as c_int, lang.as_ptr());
            if code != 0 { return Err(format!("transcription failed ({code})")); }
            Ok((0..whisper_full_n_segments(m)).map(|i| Heard {
                start: whisper_full_get_segment_t0(m, i) as f64 / 100.0,
                end: whisper_full_get_segment_t1(m, i) as f64 / 100.0,
                text: CStr::from_ptr(whisper_full_get_segment_text(m, i)).to_string_lossy().trim().to_string(),
            }).collect())
        }
    }
}

impl Drop for Model { fn drop(&mut self) { unsafe { whisper_free(self.0.as_ptr()) } } }

/// Gives one speech probability per 512 samples (0.032 s).
pub struct Vad(NonNull<RawVad>);
pub const VAD_WINDOW: usize = 512;

impl Vad {
    pub fn open(path: &Path) -> Result<Vad, String> {
        let c = c_path(path)?;
        let v = NonNull::new(unsafe { yt_vad_open(c.as_ptr()) }).ok_or_else(|| format!("couldn’t load the speech detection model: {}", path.display()))?;
        unsafe { whisper_vad_reset_state(v.as_ptr()) };
        Ok(Vad(v))
    }

    /// Pass consecutive audio in order. Every length except the last must be a multiple of `VAD_WINDOW`.
    pub fn next(&mut self, samples: &[f32]) -> Result<Vec<f32>, String> {
        let v = self.0.as_ptr();
        // SAFETY: the probabilities stay valid until the next call, and they are copied before that.
        unsafe {
            if !whisper_vad_detect_speech_no_reset(v, samples.as_ptr(), samples.len() as c_int) { return Err("speech detection failed".into()); }
            Ok(std::slice::from_raw_parts(whisper_vad_probs(v), whisper_vad_n_probs(v) as usize).to_vec())
        }
    }
}

impl Drop for Vad { fn drop(&mut self) { unsafe { whisper_vad_free(self.0.as_ptr()) } } }
