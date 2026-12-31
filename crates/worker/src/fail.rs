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
    NotYoutube "not-youtube" "E-01" "유튜브 영상 링크만 넣을 수 있어요." "";
    Playlist "playlist" "E-01" "영상 링크를 하나씩 넣어 주세요." "";
    Live "live" "E-01" "방송이 끝나고 영상이 올라오면 다시 넣어 주세요." "";
    Private "private" "E-02" "비공개 영상이라 받을 수 없어요" "영상을 올린 사람이 공개하면 다시 해 볼 수 있어요.";
    Removed "removed" "E-02" "없는 영상이에요" "지워졌거나 링크가 잘못됐을 수 있어요.";
    Login "login" "E-03" "로그인해야 볼 수 있는 영상이라 받지 않아요" "";
    Country "country" "E-04" "이 나라에서는 볼 수 없게 막아 둔 영상이에요" "";
    Blocked "blocked" "E-05" "유튜브가 지금은 받지 못하게 막고 있어요" "시간이 지난 다음 다시 해 볼 수 있어요.";
    Offline "offline" "E-06" "인터넷에 연결할 수 없어요" "연결을 확인하고 다시 해 주세요.";
    Unreadable "unreadable" "E-07" "유튜브 방식이 바뀌어서 지금은 받을 수 없어요" "소리 받는 부품의 새 버전이 나오면 될 거예요. 며칠 뒤에 다시 해 주세요.";
    Empty "empty" "E-08" "이 영상에는 추출할 말이 없어요" "";
    Crashed "crashed" "E-09" "추출하다가 문제가 생겼어요" "다른 앱을 몇 개 끄고 다시 해 주세요. 추출한 데까지는 남아 있어요.";
    NoSpace "no-space" "E-10" "맥에 저장 공간이 모자라요. 2GB쯤 비운 다음 다시 해 주세요." "";
    NoLibrary "no-library" "E-11" "보관함 폴더를 찾을 수 없어요." "";
    BadFolder "bad-folder" "E-11" "이 폴더에는 쓸 수 없어요. 다른 폴더를 골라 주세요." "";
    Locked "locked" "E-11" "보관함 폴더를 바꿀 수 없어요. Finder에서 폴더의 권한을 확인해 주세요." "";
    NoModel "no-model" "E-12" "Parrot 앱을 열어서 모델을 먼저 받아 주세요." "";
    NotFound "not-found" "E-13" "보관함에 없는 영상이에요." "";
    BadFile "bad-file" "E-18" "글 파일을 읽을 수 없어요." "";
    NotWaiting "not-waiting" "E-13" "목록에 없는 영상이에요." "";
    Dropped "dropped" "E-13" "앱에서 추출을 그만뒀어요." "";
    AppOnly "app-only" "E-14" "앱에서만 할 수 있는 일이에요." "";
    BadRequest "bad-request" "E-14" "일꾼이 모르는 부탁이에요. 앱을 새 버전으로 바꾼 다음 다시 해 주세요." "";
    Mismatch "mismatch" "E-16" "받은 파일이 이상해서 쓰지 않았어요. 다시 받아 주세요." "";
    Unknown "unknown" "E-14" "알 수 없는 문제로 추출하지 못했어요" "";
    Replaced "replaced" "E-15" "새 버전으로 바뀌고 있어요." "";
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
        assert_eq!(Why::Crashed.to_json().str("message"), Some("추출하다가 문제가 생겼어요. 다른 앱을 몇 개 끄고 다시 해 주세요. 추출한 데까지는 남아 있어요."));
    }
}
