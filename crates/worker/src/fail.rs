//! Reasons for failure and the messages shown to the user.
use std::fmt;
use std::io;
use parrot_core::json::{obj, Json};

macro_rules! reasons {
    ($($name:ident $key:literal $code:literal $title:literal $hint:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Why { $($name),* }
        impl Why {
            const ALL: &[Why] = &[$(Why::$name),*];
            /// Name written in the job file
            pub fn key(self) -> &'static str { match self { $(Why::$name => $key),* } }
            pub fn code(self) -> &'static str { match self { $(Why::$name => $code),* } }
            fn words(self) -> (&'static str, &'static str) { match self { $(Why::$name => ($title, $hint)),* } }
        }
    };
}

reasons! {
    NotYoutube "not-youtube" "E-01" "Only YouTube video links work here." "";
    Playlist "playlist" "E-01" "Add one video link at a time." "";
    Live "live" "E-01" "Add this again once the stream has ended and the video is up." "";
    Private "private" "E-02" "This video is private" "You can try again if the owner makes it public.";
    Removed "removed" "E-02" "This video doesn’t exist" "It may have been removed, or the link may be wrong.";
    Login "login" "E-03" "This video needs a sign-in, so Parrot can’t get it" "";
    Country "country" "E-04" "This video is blocked in your country" "";
    Blocked "blocked" "E-05" "YouTube is refusing downloads right now" "Try again after a while.";
    Offline "offline" "E-06" "No internet connection" "Check your connection and try again.";
    Unreadable "unreadable" "E-07" "This video can’t be downloaded right now" "YouTube changed something. Try again in a few days, once the downloader is updated.";
    Empty "empty" "E-08" "There’s no speech to transcribe in this video" "";
    Crashed "crashed" "E-09" "Something went wrong while transcribing" "Quit a few other apps and try again. What’s been transcribed so far is kept.";
    NoSpace "no-space" "E-10" "Your Mac is low on storage. Free up about 2 GB and try again." "";
    NoLibrary "no-library" "E-11" "Can’t find the library folder." "";
    BadFolder "bad-folder" "E-11" "Parrot can’t write to this folder. Choose another one." "";
    Locked "locked" "E-11" "Can’t change the library folder. Check its permissions in Finder." "";
    NoModel "no-model" "E-12" "Open the Parrot app and download the model first." "";
    NotFound "not-found" "E-13" "This video isn’t in your library." "";
    BadFile "bad-file" "E-18" "Can’t read the transcript file." "";
    NotWaiting "not-waiting" "E-13" "This video isn’t in the list." "";
    Dropped "dropped" "E-13" "Transcription was stopped in the app." "";
    AppOnly "app-only" "E-14" "This can only be done in the app." "";
    BadRequest "bad-request" "E-14" "The background worker doesn’t know this request. Update the app and try again." "";
    Mismatch "mismatch" "E-16" "The downloaded file was damaged, so it wasn’t used. Download it again." "";
    Unknown "unknown" "E-14" "Couldn’t transcribe this video" "";
    Replaced "replaced" "E-15" "Switching to the new version." "";
}

impl Why {
    pub fn from_key(key: &str) -> Why { Why::ALL.iter().copied().find(|w| w.key() == key).unwrap_or(Why::Unknown) }

    /// Name used in the log
    pub fn event(self) -> Option<&'static str> {
        Some(match self.code() {
            "E-02" => "video.unavailable",
            "E-03" | "E-04" | "E-05" => "video.blocked",
            "E-06" => "network.failed",
            "E-07" => "tool.outdated",
            "E-08" => "transcribe.empty",
            "E-09" => "transcribe.crashed",
            "E-10" => "disk.full",
            "E-16" => "download.mismatch",
            _ => return None,
        })
    }

    /// The form sent to the app and to AI agents
    pub fn to_json(self) -> Json {
        let (title, hint) = self.words();
        let end = if title.ends_with(['.', '?']) { "" } else { "." };
        obj([("code", self.code().into()), ("reason", self.key().into()), ("title", title.into()), ("hint", hint.into()),
            ("message", format!("{title}{end} {hint}").trim().into())])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// The reason, and details that only go to the log
    Because(Why, String),
    /// Not a failure: we were told to stop
    Stopped,
}

pub fn fail<T>(why: Why, detail: impl fmt::Display) -> Result<T, Fail> { Err(Fail::Because(why, detail.to_string())) }

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Fail {
        let why = match e.kind() { io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Why::NoSpace, _ => Why::Unknown };
        Fail::Because(why, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_can_be_written_and_read_back() {
        for &w in Why::ALL { assert_eq!(Why::from_key(w.key()), w); }
        assert_eq!(Why::from_key("모르는 이유"), Why::Unknown);
        assert_eq!(Why::Crashed.to_json().str("message"), Some("Something went wrong while transcribing. Quit a few other apps and try again. What’s been transcribed so far is kept."));
    }

    #[test]
    fn every_message_has_a_korean_translation() {
        let korean = include_str!("../../../swift/Sources/Parrot/Korean.swift");
        for &w in Why::ALL {
            let (title, hint) = w.words();
            for text in [title, hint] { assert!(text.is_empty() || korean.contains(&format!("\n    \"{text}\": ")), "{text}"); }
        }
    }

    #[test]
    fn every_text_in_the_app_has_a_korean_translation() {
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../swift/Sources/Parrot");
        let korean = std::fs::read_to_string(app.join("Korean.swift")).unwrap();
        let mut seen = 0;
        for file in [&app, &app.join("App")].into_iter().flat_map(|d| std::fs::read_dir(d).unwrap()).map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "swift")) {
            for part in std::fs::read_to_string(&file).unwrap().split("L(\"").skip(1) {
                let (text, rest) = part.split_once('"').unwrap();
                let key = if rest.starts_with(", in: \"menu\"") { format!("menu/{text}") } else { text.to_string() };
                assert!(korean.contains(&format!("\n    \"{key}\": ")), "{key} in {}", file.display());
                seen += 1;
            }
        }
        assert!(seen > 100, "{seen}");
    }
}
