//! Decides which language is spoken where, before transcription starts, so every model it needs is known up front.
use crate::chunks::Span;
use std::collections::BTreeMap;
use parrot_core::json::{obj, Json};

/// Speech heard at a time to tell its language
const LONGEST: f64 = 15.0;
/// A pause this long may come before a change of language
const PAUSE: f64 = 0.35;
/// Don't judge less speech than this by itself
const SHORTEST: f64 = 1.5;
/// A language needs this much speech in the video before we ask for its model
const ENOUGH: f64 = 5.0;

/// A stretch in one language
#[derive(Clone, Debug, PartialEq)]
pub struct Run { pub start: f64, pub end: f64, pub language: String }

impl Run {
    pub fn to_json(&self) -> Json { obj([("start", self.start.into()), ("end", self.end.into()), ("language", self.language.as_str().into())]) }
    pub fn from_json(j: &Json) -> Option<Run> { Some(Run { start: j.num("start")?, end: j.num("end")?, language: j.str("language")?.to_string() }) }
}

/// The language most of the video is in
pub fn main_language(runs: &[Run]) -> Option<&str> {
    let total = |l: &str| runs.iter().filter(|r| r.language == l).map(|r| r.end - r.start).sum::<f64>();
    runs.iter().map(|r| r.language.as_str()).max_by(|a, b| total(a).total_cmp(&total(b)))
}

/// How sure we must be, given this many seconds of speech
fn sure(seconds: f64) -> f32 { if seconds < 2.0 { 0.85 } else if seconds < 5.0 { 0.75 } else { 0.6 } }

/// Groups speech into pieces whose language is checked one by one
pub fn pieces(speech: &[Span]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for &(mut a, b) in speech {
        if let Some(last) = out.last_mut() {
            let short = last.1 - last.0 < SHORTEST || b - a < SHORTEST;
            if a - last.1 < PAUSE.max(if short { 1.0 } else { 0.0 }) && b - last.0 <= LONGEST { last.1 = b; continue; }
        }
        while b - a > LONGEST { out.push((a, a + LONGEST)); a += LONGEST; }
        out.push((a, b));
    }
    out
}

/// A piece with its most likely language and how likely that is. `None` if it is no language we know
pub type Heard = (Span, Option<String>, f32);

/// Joins what was heard in each piece into runs that cover the whole video. Unsure pieces and languages that hardly appear go with the language before them.
pub fn runs(heard: &[Heard], seconds: f64) -> Vec<Run> {
    let totals = totals(heard);
    let Some(main) = totals.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|(l, _)| l.clone()) else { return Vec::new() };
    let mut out: Vec<Run> = Vec::new();
    for h in heard {
        let Some(language) = clear(h).filter(|l| *l == main || totals[l] >= ENOUGH) else { continue };
        let (start, end) = h.0;
        match out.last_mut() {
            Some(last) if last.language == language => last.end = end,
            Some(last) => {
                // Change in the middle of the pause
                let before = heard.iter().map(|o| o.0 .1).filter(|&e| e <= start).fold(last.end, f64::max);
                let middle = (before + start) / 2.0;
                last.end = middle;
                out.push(Run { start: middle, end, language });
            }
            None => out.push(Run { start: 0.0, end, language }),
        }
    }
    if out.is_empty() { out.push(Run { start: 0.0, end: seconds, language: main }); }
    if let Some(last) = out.last_mut() { last.end = seconds; }
    out
}

/// The language of a piece, if we can be sure of it
fn clear((span, language, p): &Heard) -> Option<String> { language.clone().filter(|_| *p >= sure(span.1 - span.0)) }

/// Seconds of speech in each language
fn totals(heard: &[Heard]) -> BTreeMap<String, f64> {
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    for h in heard { if let Some(l) = clear(h) { *out.entry(l).or_default() += h.0 .1 - h.0 .0; } }
    if out.is_empty() {
        // Nothing was clear enough: take whatever was most likely over all
        for (span, l, p) in heard { if let Some(l) = l { *out.entry(l.clone()).or_default() += (span.1 - span.0) * f64::from(*p); } }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(list: &[(f64, f64, &str, f32)]) -> Vec<Heard> { list.iter().map(|&(a, b, l, p)| ((a, b), (!l.is_empty()).then(|| l.to_string()), p)).collect() }
    fn short(runs: &[Run]) -> Vec<(f64, f64, &str)> { runs.iter().map(|r| (r.start, r.end, r.language.as_str())).collect() }

    #[test]
    fn speech_is_split_at_pauses() {
        assert_eq!(pieces(&[(0.0, 4.0), (4.2, 8.0), (9.0, 12.0)]), [(0.0, 8.0), (9.0, 12.0)]);
        assert_eq!(pieces(&[(0.0, 4.0), (4.6, 5.0)]), [(0.0, 5.0)], "짧은 말은 가까운 말과 함께 듣는다");
        assert_eq!(pieces(&[(1.0, 40.0)]), [(1.0, 16.0), (16.0, 31.0), (31.0, 40.0)]);
        assert!(pieces(&[]).is_empty());
    }

    #[test]
    fn runs_cover_the_video() {
        assert_eq!(short(&runs(&heard(&[(1.0, 9.0, "ko", 0.9), (10.0, 18.0, "en", 0.9), (20.0, 28.0, "ko", 0.9)]), 30.0)), [(0.0, 9.5, "ko"), (9.5, 19.0, "en"), (19.0, 30.0, "ko")]);
    }

    #[test]
    fn doubtful_speech_stays_in_the_language_before_it() {
        let h = heard(&[(1.0, 9.0, "ko", 0.9), (10.0, 18.0, "ja", 0.4), (20.0, 22.0, "en", 0.95), (23.0, 30.0, "", 0.9), (31.0, 39.0, "ko", 0.9)]);
        assert_eq!(short(&runs(&h, 40.0)), [(0.0, 40.0, "ko")], "영어가 2초뿐이면 모델을 새로 받지 않는다");
        assert_eq!(short(&runs(&heard(&[(1.0, 3.0, "ja", 0.4), (4.0, 9.0, "ko", 0.5)]), 10.0)), [(0.0, 10.0, "ko")]);
        assert!(runs(&heard(&[(1.0, 3.0, "", 0.9)]), 10.0).is_empty());
    }
}
