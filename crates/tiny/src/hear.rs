//! Transcribes a stretch of a recording piece by piece. A piece ends where the speaker does, or is cut after about 20 seconds.
use crate::model::Model;
use crate::words::*;
use crate::{Res, RATE};

/// Samples per frame (40 ms)
const FRAME: usize = 640;
const SECOND: usize = RATE / FRAME;
/// This much silence ends a sentence
const LONG_PAUSE: usize = 3 * SECOND;
/// Longest piece, counted from its first speech
const LONGEST: usize = 20 * SECOND;
/// Silence after which we ask the model whether the speaker has finished
const SHORT_PAUSE: usize = 6;
/// Silence added after a piece, so its last word is written
const TAIL: usize = 20;
/// Least silence before the first speech. Without it the first word can be lost
const LEAD: usize = 8;

/// Whether each 40 ms frame has speech, from speech probabilities per `window` samples
pub fn flags(probs: &[f32], window: usize, speech: (f32, f32)) -> Vec<bool> {
    let mut on = false;
    let mut windows = probs.iter().enumerate().peekable();
    (1..=(probs.len() * window).div_ceil(FRAME)).map(|f| {
        while let Some((_, &p)) = windows.next_if(|w| (w.0 + 1) * window <= f * FRAME) { on = p > speech.0 || (on && p > speech.1); }
        on
    }).collect()
}

/// What the model hears: silence before the speech cut to 1 second, long pauses to 1.6. Returns the frames to keep, where `None` is added silence.
fn worth_hearing(flags: &[bool]) -> Vec<Option<usize>> {
    let mut keep = Vec::new();
    let mut i = 0;
    while i < flags.len() {
        if flags[i] { keep.push(Some(i)); i += 1; continue; }
        let end = (i..flags.len()).find(|&j| flags[j]).unwrap_or(flags.len());
        let (first, last) = (i == 0, end == flags.len());
        keep.extend((i..end).filter(|k| if first { end - k <= SECOND } else if last { k - i < TAIL || end - i <= 2 * TAIL } else { end - i <= 2 * TAIL || k - i < TAIL || end - k <= TAIL }).map(Some));
        if first && !last { for _ in end - i..LEAD { keep.insert(0, None); } }
        i = end;
    }
    if flags.first() == Some(&true) { keep.splice(0..0, [None; LEAD]); }
    keep
}

/// Reads the sound between two samples
pub type Read<'a> = dyn Fn(usize, usize) -> Res<Vec<f32>> + 'a;

/// Words of one piece, and where it starts and ends in seconds
#[derive(Clone, Debug, PartialEq)]
pub struct Piece { pub start: f64, pub end: f64, pub words: Vec<Word> }

pub struct Hearing<'a> {
    model: &'a Model, language: usize, flags: &'a [bool], read: &'a Read<'a>,
    /// Frames: start of the stretch, start of the next piece, end of the stretch
    first: usize, at: usize, end: usize,
    /// Frames before `at` that the next piece hears again
    again: usize,
    /// Whether the next word starts a sentence
    fresh: bool,
    last_word: f64,
}

/// What the model made of the sound of one piece
struct Heard {
    encoded: Vec<f32>,
    /// The frame each row of `encoded` comes from
    rows: Vec<usize>,
    /// Where the piece ends
    to: usize,
    /// Whether the speaker had finished there
    ended: bool,
    /// Where the sound stopped, if that was before `to`
    until: Option<usize>,
}

/// How much is heard again after a cut: more when it was in the middle of a sentence
fn again_after(sentence: bool) -> usize { if sentence { SECOND } else { 4 * SECOND } }

impl<'a> Hearing<'a> {
    /// `from`, `to`: seconds. `done`: the end of the last piece of an earlier run to continue from, and whether it ended a sentence.
    pub fn new(model: &'a Model, language: usize, flags: &'a [bool], read: &'a Read<'a>, (from, to): (f64, f64), done: Option<(f64, bool)>) -> Hearing<'a> {
        let frame = |s: f64| ((s / FRAME_SECONDS).round() as usize).min(flags.len());
        let (first, at) = (frame(from), frame(done.map_or(from, |d| d.0.max(from))));
        let fresh = done.is_none_or(|d| d.1);
        let again = if done.is_some() { again_after(fresh) } else { 0 };
        Hearing { model, language, flags, read, first, at, end: frame(to), again, fresh, last_word: at as f64 * FRAME_SECONDS }
    }

    /// The sound of frames `from..to`, and the frame each row of the result comes from
    fn sound(&self, from: usize, to: usize, tail: usize) -> Res<(Vec<f32>, Vec<usize>)> {
        let sound = (self.read)(from * FRAME, to * FRAME)?;
        let keep = worth_hearing(&self.flags[from..to]);
        let first = keep.iter().flatten().next().copied().unwrap_or(0);
        let mut out = Vec::with_capacity((keep.len() + tail) * FRAME);
        for k in &keep {
            let at = k.map_or(sound.len(), |k| k * FRAME).min(sound.len());
            out.extend_from_slice(&sound[at..(at + FRAME).min(sound.len())]);
            out.resize(out.len().next_multiple_of(FRAME) + if k.is_none() { FRAME } else { 0 }, 0.0);
        }
        let rows = keep.iter().map(|k| from + k.unwrap_or(first)).collect();
        out.resize(out.len() + tail * FRAME, 0.0);
        Ok((out, rows))
    }

    /// Hears from the next speech until the speaker has finished, or as much as fits in one piece
    fn hear(&self, speech: usize) -> Res<Heard> {
        let m = self.model;
        let from = self.at.saturating_sub(self.again).max(self.first);
        let limit = (speech + LONGEST).min(self.end);
        let (mut to, mut quiet) = (speech, 0);
        while to < limit && quiet < LONG_PAUSE {
            quiet = if self.flags[to] { 0 } else { quiet + 1 };
            to += 1;
            let after = to + SHORT_PAUSE;
            if quiet == SHORT_PAUSE && m.decoder.finds_turn_end() && after <= self.end && !self.flags[to..after].contains(&true) {
                let (sound, rows) = self.sound(from, to, 0)?;
                let encoded = m.encode(&sound, self.language);
                if !encoded.is_empty() && m.decoder.turn_end(&encoded, self.language).is_some_and(|p| p > 0.5) {
                    // Silence added here would make the model less sure, and it isn't needed: this is what gets transcribed
                    return Ok(Heard { encoded, rows, to: after, ended: true, until: Some(to) });
                }
            }
        }
        let (sound, rows) = self.sound(from, to, TAIL)?;
        Ok(Heard { encoded: m.encode(&sound, self.language), rows, to, ended: quiet >= LONG_PAUSE || to == self.end, until: None })
    }

    /// For a piece cut while the speaker goes on: keeps whole sentences, or cuts at the longest pause. The rest is heard again with the next piece.
    fn keep_sentences(&mut self, words: &mut Vec<Draft>, to: usize) {
        let style = &self.model.styles[self.language];
        let sentence = (0..words.len() - 1).rev().find(|&i| style.ends(&words[i].text));
        // A cut inside a word would leave a space there, so that takes a much longer pause
        let pause = |i: &usize| words[i + 1].first - words[*i].last - if words[i + 1].joined { 0.3 } else { 0.0 };
        let cut = sentence.or_else(|| (0..words.len() - 1).max_by(|a, b| pause(a).total_cmp(&pause(b)))).unwrap_or(0);
        let middle = ((words[cut].last + words[cut + 1].first) / 2.0 / FRAME_SECONDS).round() as usize;
        self.at = middle.clamp(self.at + 1, to);
        self.again = again_after(sentence.is_some());
        words.truncate(cut + 1);
    }

    /// The next piece that has words. `None` at the end.
    pub fn next_piece(&mut self) -> Res<Option<Piece>> {
        let (m, style) = (self.model, &self.model.styles[self.language]);
        while let Some(speech) = (self.at..self.end).find(|&f| self.flags[f]) {
            let heard = self.hear(speech)?;
            let mut tokens = m.text(&heard.encoded, self.language);
            for t in &mut tokens { t.frame = heard.rows[(t.frame as usize).min(heard.rows.len() - 1)] as u32; }
            let mut words = since(drafts(&m.pieces, &tokens), self.at as f64 * FRAME_SECONDS - 0.02);
            if let (Some(until), Some(w)) = (heard.until, words.last_mut()) { heard_until(w, until as f64 * FRAME_SECONDS); }
            let start = self.at;
            if heard.ended || words.len() < 2 {
                if let Some(w) = words.last_mut().filter(|w| heard.ended && !style.ends(&w.text)) { w.text = style.stopped(&w.text); }
                (self.at, self.again) = (heard.to, 0);
            } else {
                self.keep_sentences(&mut words, heard.to);
            }
            let Some(last) = words.last() else { continue };
            let fresh = std::mem::replace(&mut self.fresh, style.ends(&last.text));
            if fresh { words[0].text = capital(&words[0].text); }
            pair_quotes(&mut words);
            let times = times(&words, self.last_word, |f| self.flags.get(f).copied().unwrap_or(false));
            if let Some(t) = times.last() { self.last_word = t.1; }
            let words = words.into_iter().zip(times).map(|(w, (start, end))| Word { text: style.quoted(w.text), start, end, joined: w.joined }).collect();
            return Ok(Some(Piece { start: start as f64 * FRAME_SECONDS, end: self.at as f64 * FRAME_SECONDS, words }));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_per_frame() {
        // 512-sample windows end at 0.8, 1.6, 2.4, 3.2, 4.0 frames
        assert_eq!(flags(&[0.9, 0.4, 0.4, 0.1, 0.6], 512, (0.5, 0.35)), [true, true, true, true]);
        assert_eq!(flags(&[0.1, 0.1, 0.9, 0.1, 0.1], 512, (0.5, 0.35)), [false, false, true, false]);
    }

    #[test]
    fn long_silence_is_cut() {
        let mut f = vec![false; 100];
        f.extend(vec![true; 10]);
        f.extend(vec![false; 100]);
        f.extend(vec![true; 10]);
        f.extend(vec![false; 75]);
        let k = worth_hearing(&f);
        assert_eq!((k[0], k.len()), (Some(75), 25 + 10 + 40 + 10 + 20));
        let k = worth_hearing(&[vec![false; 3], vec![true; 5]].concat());
        assert_eq!((k[4], k[5], k.len()), (None, Some(0), LEAD + 5));
        assert_eq!(worth_hearing(&[true; 5]).len(), LEAD + 5);
    }
}
