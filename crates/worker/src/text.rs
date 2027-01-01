//! Groups transcribed speech into paragraphs. The words are left as they are.
use crate::whisper::Heard;
use parrot_core::json::{obj, Json};

/// A gap in speech longer than this gets `QUIET_TEXT`
pub const QUIET: f64 = 10.0;
pub const QUIET_TEXT: &str = "(no speech)";
const PAUSE: f64 = 1.0;
const SOFT_LIMIT: f64 = 20.0;
const HARD_LIMIT: f64 = 40.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Para { pub at: f64, pub text: String }

impl Para { pub fn to_json(&self) -> Json { obj([("at", self.at.into()), ("text", self.text.as_str().into())]) } }

pub fn sentence_ended(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', '”', '“', '’', '»', ')', '」', '』']).ends_with(['.', '?', '!', '…', '。', '？', '！', '।', '။', '።', '։', '۔', '؟'])
}

/// `segments` are in time order, with times relative to the whole video. `total` is the length of the video.
pub fn paragraphs(segments: &[Heard], total: f64) -> Vec<Para> {
    let mut out: Vec<Para> = Vec::new();
    let mut open = false;
    let mut heard_until = 0.0;
    for s in segments.iter().filter(|s| !s.text.is_empty()) {
        if s.start - heard_until > QUIET {
            out.push(Para { at: heard_until, text: QUIET_TEXT.into() });
            open = false;
        }
        match out.last_mut() {
            Some(p) if open => {
                let ended = sentence_ended(&p.text);
                let length = s.end - p.at;
                if (ended && (s.start - heard_until > PAUSE || heard_until - p.at > SOFT_LIMIT)) || length > HARD_LIMIT {
                    out.push(Para { at: s.start, text: s.text.clone() });
                } else {
                    p.text.push(' ');
                    p.text.push_str(&s.text);
                }
            }
            _ => out.push(Para { at: s.start, text: s.text.clone() }),
        }
        open = true;
        heard_until = s.end.max(heard_until);
    }
    if total - heard_until > QUIET { out.push(Para { at: heard_until, text: QUIET_TEXT.into() }); }
    out
}

/// Whether the same phrase of more than 10 characters is said three times in a row. Spaces and punctuation are ignored.
pub fn repeats(segments: &[Heard]) -> bool {
    let all: Vec<char> = segments.iter().flat_map(|s| s.text.chars()).filter(|c| c.is_alphanumeric()).collect();
    (11..=all.len() / 3).any(|n| {
        // Count how long the text keeps matching itself n characters later. A run of 2n means it was said three times
        let mut run = 0;
        (0..all.len() - n).any(|i| { run = if all[i] == all[i + n] { run + 1 } else { 0 }; run >= 2 * n })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(items: &[(f64, f64, &str)]) -> Vec<Heard> { items.iter().map(|&(start, end, t)| Heard { start, end, text: t.into() }).collect() }
    fn shape(p: &[Para]) -> Vec<(f64, &str)> { p.iter().map(|p| (p.at, p.text.as_str())).collect() }

    #[test]
    fn new_paragraph_after_sentence_and_pause() {
        let p = paragraphs(&heard(&[(0.5, 2.0, "하나."), (2.5, 4.0, "둘"), (6.0, 7.0, "셋."), (8.5, 9.0, "넷")]), 9.0);
        assert_eq!(shape(&p), [(0.5, "하나. 둘 셋."), (8.5, "넷")]);
    }

    #[test]
    fn long_talk_is_cut_at_sentence_or_forty_seconds() {
        let ended: Vec<_> = (0..12).map(|i| (f64::from(i) * 5.0, f64::from(i) * 5.0 + 5.0, "말.")).collect();
        let at: Vec<_> = paragraphs(&heard(&ended), 60.0).iter().map(|p| p.at).collect();
        assert_eq!(at, [0.0, 25.0, 50.0]);
        let endless: Vec<_> = (0..12).map(|i| (f64::from(i) * 7.0, f64::from(i) * 7.0 + 7.0, "말")).collect();
        let at: Vec<_> = paragraphs(&heard(&endless), 84.0).iter().map(|p| p.at).collect();
        assert_eq!(at, [0.0, 35.0, 70.0]);
    }

    #[test]
    fn marks_long_silence_everywhere() {
        let p = paragraphs(&heard(&[(17.0, 20.0, "시작"), (29.0, 31.0, "이어서"), (41.5, 42.0, "끝")]), 60.0);
        assert_eq!(shape(&p), [(0.0, QUIET_TEXT), (17.0, "시작 이어서"), (31.0, QUIET_TEXT), (41.5, "끝"), (42.0, QUIET_TEXT)]);
        assert_eq!(shape(&paragraphs(&[], 17.0)), [(0.0, QUIET_TEXT)]);
        assert!(paragraphs(&[], 5.0).is_empty());
    }

    #[test]
    fn finds_what_is_said_three_times() {
        let r = |t: &str| repeats(&heard(&[(0.0, 1.0, t)]));
        assert!(r("앞말. 시청해 주셔서 정말 감사합니다. 시청해 주셔서 정말 감사합니다! 시청해주셔서 정말 감사합니다 뒷말"));
        assert!(repeats(&heard(&[(0.0, 1.0, "오늘은 날씨가 아주 좋습니다."); 3])));
        assert!(!repeats(&heard(&[(0.0, 1.0, "오늘은 날씨가 아주 좋습니다."); 2])));
        assert!(!r("오늘 강의에서 다룰 내용을 먼저 보겠습니다. 정말로 중요한 이야기입니다. 정말로 중요한 이야기입니다. 그러면 첫 번째 주제로 넘어가 볼까요?"), "두 번은 실제로 한 말이다");
        assert!(!r("아 네 아 네 아 네 아 네 아 네"), "짧은 말은 실제로 되풀이하기도 한다");
        assert!(!r(""));
    }
}
