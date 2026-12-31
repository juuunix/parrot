//! Finds the parts with speech and cuts them into chunks at quiet moments. Times are in seconds.

/// Longest chunk. Whisper listens to 30 seconds at a time.
pub const LONGEST: f64 = 28.0;
/// A longer pause than this splits the chunk. Given silence, Whisper makes up words.
const BREAK: f64 = 2.0;
/// When a long stretch has to be cut, fill at least this much
const FILL: f64 = 12.0;
const ENTER: f32 = 0.5;
const LEAVE: f32 = 0.35;
const MIN_SPEECH: f64 = 0.25;
const MIN_SILENCE: f64 = 0.1;
/// Extra audio kept before and after speech. It was more accurate than 0.2 s in three of four test videos
const PAD: f64 = 0.3;

pub type Span = (f64, f64);

/// Finds the parts with speech from the probabilities (one per `step` seconds).
pub fn speech(probs: &[f32], step: f64) -> Vec<Span> {
    let mut raw: Vec<Span> = Vec::new();
    let mut start = None;
    let mut quiet_from = None;
    for (i, &p) in probs.iter().chain([&0.0]).enumerate() {
        let t = i as f64 * step;
        if p >= ENTER { start.get_or_insert(t); quiet_from = None; }
        else if p < LEAVE || i == probs.len() {
            if let Some(s) = start {
                let q = *quiet_from.get_or_insert(t);
                if t - q >= MIN_SILENCE || i == probs.len() {
                    if q - s >= MIN_SPEECH { raw.push((s, q)); }
                    start = None;
                    quiet_from = None;
                }
            }
        }
    }
    // Widen each part a little and merge those that overlap
    let end = probs.len() as f64 * step;
    let mut out: Vec<Span> = Vec::new();
    for (a, b) in raw {
        let (a, b) = ((a - PAD).max(0.0), (b + PAD).min(end));
        match out.last_mut() { Some(last) if a <= last.1 => last.1 = b, _ => out.push((a, b)) }
    }
    out
}

/// The quietest moment between `from` and `to`: where the probabilities within about 0.1 s on each side are lowest.
pub fn quietest(probs: &[f32], step: f64, from: f64, to: f64) -> f64 {
    let (a, b) = ((from / step) as usize, ((to / step) as usize).min(probs.len()));
    let score = |i: usize| -> f32 { probs[i.saturating_sub(3)..(i + 4).min(probs.len())].iter().sum() };
    (a..b).min_by(|&x, &y| score(x).total_cmp(&score(y))).map_or(to, |i| (i as f64 + 0.5) * step)
}

pub fn chunks(speech: &[Span], probs: &[f32], step: f64) -> Vec<Span> {
    let mut out = Vec::new();
    let mut rest: std::collections::VecDeque<Span> = speech.iter().copied().collect();
    while let Some((start, first_end)) = rest.pop_front() {
        if first_end - start > LONGEST {
            let cut = quietest(probs, step, start + FILL, start + LONGEST);
            out.push((start, cut));
            rest.push_front((cut, first_end));
            continue;
        }
        // Collect as much as fits
        let mut spans = vec![(start, first_end)];
        while let Some(&(a, b)) = rest.front() {
            let end = spans[spans.len() - 1].1;
            if a - end > BREAK { break; }
            if b - start > LONGEST && end - start < FILL {
                // Still short but the next speech is long: take it up to a quiet moment. A chunk that is too short lacks context and gets misheard
                let cut = quietest(probs, step, a.max(start + FILL), start + LONGEST);
                spans.push((a, cut));
                rest[0].0 = cut;
                break;
            }
            if b - start > LONGEST {
                // More follows: once it is filled enough, cut at the longest pause
                let gap = |i: usize| if i < spans.len() { spans[i].0 - spans[i - 1].1 } else { a - end };
                let keep = (1..=spans.len()).filter(|&i| spans[i - 1].1 - start >= FILL).max_by(|&x, &y| gap(x).total_cmp(&gap(y))).unwrap_or(spans.len());
                for s in spans.drain(keep..).rev() { rest.push_front(s); }
                break;
            }
            spans.push((a, b));
            rest.pop_front();
        }
        out.push((start, spans[spans.len() - 1].1));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const STEP: f64 = 0.032;

    fn probs(seconds: f64, spans: &[Span]) -> Vec<f32> {
        (0..(seconds / STEP) as usize).map(|i| { let t = i as f64 * STEP; if spans.iter().any(|s| s.0 <= t && t < s.1) { 0.9 } else { 0.02 } }).collect()
    }

    fn check(speech: &[Span], chunks: &[Span]) {
        for c in chunks { assert!(c.1 - c.0 <= LONGEST + 1e-9 && c.1 > c.0, "{c:?}"); }
        for w in chunks.windows(2) { assert!(w[0].1 <= w[1].0); }
        let inside = |t: f64| chunks.iter().any(|c| c.0 <= t && t <= c.1);
        for s in speech { let mut t = s.0; while t < s.1 { assert!(inside(t), "{t}초가 빠짐"); t += 0.05; } }
    }

    #[test]
    fn finds_speech_and_ignores_clicks() {
        let s = speech(&probs(20.0, &[(1.0, 1.1), (3.0, 6.0), (6.05, 8.0), (15.0, 20.0)]), STEP);
        assert_eq!(s.len(), 2);
        assert!((s[0].0 - (3.0 - PAD)).abs() < 0.05 && (s[0].1 - (8.0 + PAD)).abs() < 0.05);
        assert!((s[1].1 - 20.0).abs() < 0.05);
        assert!(speech(&[], STEP).is_empty());
    }

    #[test]
    fn cuts_at_pauses_and_never_loses_speech() {
        let mut spans = Vec::new();
        let mut t = 0.5;
        for i in 0..200 { let len = 0.6 + f64::from(i * 7 % 50) / 10.0; spans.push((t, t + len)); t += len + 0.45 + f64::from(i * 13 % 40) / 12.0; }
        spans.push((t, t + 100.0)); // 100 seconds without a pause
        let p = probs(t + 101.0, &spans);
        let s = speech(&p, STEP);
        let c = chunks(&s, &p, STEP);
        check(&s, &c);
        for w in s.windows(2) { if w[1].0 - w[0].1 > BREAK { assert!(c.iter().any(|c| c.0 == w[1].0), "길게 쉰 곳에서 나눈다"); } }
    }

    #[test]
    fn short_words_join_the_long_speech_that_follows() {
        let spans = [(0.0, 2.0), (2.5, 60.0)];
        let mut p = probs(60.0, &spans);
        for x in &mut p[(20.0 / STEP) as usize..(20.1 / STEP) as usize] { *x = 0.4; }
        let c = chunks(&spans, &p, STEP);
        assert!(c[0].0 == 0.0 && (c[0].1 - 20.05).abs() < 0.15, "{c:?}");
        check(&spans, &c);
    }

    #[test]
    fn long_speech_is_cut_at_the_quietest_moment() {
        let mut p = vec![0.9; (40.0 / STEP) as usize];
        for x in &mut p[(20.0 / STEP) as usize..(20.1 / STEP) as usize] { *x = 0.4; }
        let c = chunks(&speech(&p, STEP), &p, STEP);
        assert_eq!(c.len(), 2);
        assert!((c[0].1 - 20.05).abs() < 0.15, "{c:?}");
    }
}
