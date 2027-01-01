//! Words out of text pieces, with their times.
use crate::decode::{Token, TURN_END};

/// Seconds per encoder frame
pub const FRAME_SECONDS: f64 = 0.04;
/// How late the models write a word after its sound, in seconds
const LATE: f64 = 0.32;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Written right after the word before it, without a space
    pub joined: bool,
}

/// A word with the times its pieces were written at
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub first: f64,
    pub last: f64,
    /// When its last letter was written. Punctuation often comes only after the pause.
    pub letter: f64,
    /// Where each piece starts in `text`, and when it was written
    pieces: Vec<(usize, f64)>,
    pub joined: bool,
}

/// How a language writes its sentences
#[derive(Clone, Debug)]
pub struct Style { pub code: String, pub stop: Option<char>, pub quotes: Option<(char, char)>, pub ends: String, pub trim: String }

/// "▁" starts a word
pub fn drafts(pieces: &[String], tokens: &[Token]) -> Vec<Draft> {
    let mut out: Vec<Draft> = Vec::new();
    for t in tokens.iter().filter(|t| t.id != TURN_END) {
        let (piece, time) = (pieces.get(t.id as usize).map_or("", |p| p), f64::from(t.frame) * FRAME_SECONDS);
        match out.last_mut() {
            Some(w) if !piece.starts_with('▁') => {
                w.pieces.push((w.text.len(), time));
                w.text.push_str(piece);
                w.last = time;
                if piece.chars().any(char::is_alphanumeric) { w.letter = time; }
            }
            _ => out.push(Draft { text: piece.replace('▁', ""), first: time, last: time, letter: time, pieces: vec![(0, time)], joined: false }),
        }
    }
    out.retain(|w| !w.text.is_empty());
    out
}

/// Letters of scripts that don't put spaces between words
fn unspaced(c: char) -> bool {
    c.is_alphabetic() && matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}' | '\u{2E80}'..='\u{312F}' | '\u{3190}'..='\u{A4CF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

/// Vowel and tone marks of those scripts. They belong to the letter before them.
fn mark(c: char) -> bool {
    matches!(c, '\u{0E30}'..='\u{0E3A}' | '\u{0E45}'..='\u{0E4E}' | '\u{0EB0}'..='\u{0EBD}' | '\u{0EC6}'..='\u{0ECE}' | '\u{102B}'..='\u{103E}' | '\u{1056}'..='\u{1059}' | '\u{105E}'..='\u{1060}'
        | '\u{1062}'..='\u{1064}' | '\u{1067}'..='\u{106D}' | '\u{1071}'..='\u{1074}' | '\u{1082}'..='\u{108D}' | '\u{17B4}'..='\u{17D3}')
}

/// Words from `time` on. Without spaces one "word" can be a whole phrase, so that one is cut inside.
pub fn since(words: Vec<Draft>, time: f64) -> Vec<Draft> {
    words.into_iter().filter_map(|mut w| {
        if w.first >= time { return Some(w); }
        let (at, first) = *w.pieces.iter().find(|&&(at, t)| {
            let (before, next) = (w.text[..at].chars().next_back(), w.text[at..].chars().next());
            // A Khmer letter can hang below the one before it
            t >= time && before != Some('\u{17D2}') && next.is_some_and(|c| c.is_alphanumeric() && !mark(c) && (unspaced(c) || before.is_some_and(unspaced)))
        })?;
        w.pieces = w.pieces.iter().filter(|p| p.0 >= at).map(|p| (p.0 - at, p.1)).collect();
        (w.text, w.first, w.joined) = (w.text[at..].to_string(), first, true);
        Some(w)
    }).collect()
}

/// The word was heard only up to `time`, so it may have been written earlier than usual
pub fn heard_until(w: &mut Draft, time: f64) { w.letter = w.letter.max(time + LATE - FRAME_SECONDS); }

/// When each word is heard: from the end of the one before it, without the silence on both sides. `from`: the end of the word before the first.
pub fn times(words: &[Draft], from: f64, voiced: impl Fn(usize) -> bool) -> Vec<(f64, f64)> {
    let frame = |t: f64| (t / FRAME_SECONDS).round().max(0.0) as usize;
    let mut before = frame(from);
    let mut out: Vec<(usize, usize)> = words.iter().map(|w| {
        let mut a = frame(w.first - LATE).max(before);
        let mut b = frame(w.letter.max(w.first) + FRAME_SECONDS - LATE).max(a + 1);
        while b - a > 1 && !voiced(a) { a += 1; }
        while b - a > 1 && !voiced(b - 1) { b -= 1; }
        before = b;
        (a, b)
    }).collect();
    // Close a gap too short to hear
    for i in 1..out.len() { if out[i].0 - out[i - 1].1 <= 3 { out[i - 1].1 = out[i].0; } }
    out.into_iter().map(|(a, b)| (a as f64 * FRAME_SECONDS, b as f64 * FRAME_SECONDS)).collect()
}

impl Style {
    /// Whether the word ends a sentence
    pub fn ends(&self, word: &str) -> bool {
        word.trim_end_matches(['"', '\'', '»', '”', '’', '」', '』']).ends_with(|c| matches!(c, '.' | '?' | '!' | '…' | '。' | '？' | '！' | '।' | '။' | '។' | '።' | '፧' | '։' | '؟' | '۔') || self.ends.contains(c))
    }
    /// The word with a full stop instead of a comma or nothing, if the language uses one
    pub fn stopped(&self, word: &str) -> String {
        let plain = word.trim_end_matches(|c| matches!(c, ',' | ';' | ':' | '—' | '–' | '-' | '،' | '؛' | '、' | '，' | '၊' | '፣' | '፤') || self.trim.contains(c));
        plain.chars().chain(self.stop).collect()
    }
    /// The models write « and » for every language
    pub fn quoted(&self, word: String) -> String {
        let usual = match self.code.split(['-', '_']).next() {
            Some("fr" | "ru" | "uk" | "be" | "it" | "es" | "pt" | "el" | "fa" | "hy" | "no") => ('«', '»'),
            Some("de" | "cs" | "sk" | "bg" | "sl") => ('„', '“'),
            _ => ('“', '”'),
        };
        let (open, close) = self.quotes.unwrap_or(usual);
        word.replace('«', &open.to_string()).replace('»', &close.to_string())
    }
}

/// The first letter in upper case
pub fn capital(word: &str) -> String {
    match word.char_indices().find(|(_, c)| c.is_alphanumeric()) {
        Some((i, c)) => format!("{}{}{}", &word[..i], c.to_uppercase(), &word[i + c.len_utf8()..]),
        None => word.to_string(),
    }
}

/// Keeps only quotation marks that pair up. The models put them in the right place but often in the wrong direction.
pub fn pair_quotes(words: &mut Vec<Draft>) {
    let mut open: Option<(usize, usize)> = None;
    let mut drop = Vec::new();
    for (i, w) in words.iter_mut().enumerate() {
        let letters = |c: &(usize, char)| c.1.is_alphanumeric();
        let first = w.text.char_indices().find(letters).map_or(w.text.len(), |c| c.0);
        let text: String = w.text.char_indices().map(|(at, c)| match c { '»' if at < first => '«', '«' if at > first => '»', c => c }).collect();
        w.text = text;
        for (at, c) in w.text.char_indices() {
            match (c, open) {
                ('«', Some(old)) => { drop.push(old); open = Some((i, at)); }
                ('«', None) => open = Some((i, at)),
                ('»', Some(_)) => open = None,
                ('»', None) => drop.push((i, at)),
                _ => {}
            }
        }
    }
    drop.extend(open);
    drop.sort_unstable();
    for (i, at) in drop.into_iter().rev() { words[i].text.remove(at); }
    words.retain(|w| !w.text.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(code: &str) -> Style { Style { code: code.into(), stop: Some('.'), quotes: None, ends: String::new(), trim: String::new() } }
    fn words(s: &str) -> Vec<Draft> { s.split(' ').map(|w| Draft { text: w.into(), ..Draft::default() }).collect() }

    #[test]
    fn pieces_become_words() {
        let pieces: Vec<String> = ["", "▁안", "녕", ".", "▁네"].map(String::from).into();
        let t = |id, frame| Token { id, frame };
        let d = drafts(&pieces, &[t(1, 10), t(2, 20), t(3, 50), t(TURN_END, 51), t(4, 100)]);
        assert_eq!(d.iter().map(|w| (w.text.as_str(), w.first, w.letter, w.last)).collect::<Vec<_>>(), [("안녕.", 0.4, 0.8, 2.0), ("네", 4.0, 4.0, 4.0)]);
        // Silence on both sides is left out
        assert_eq!(times(&d, 0.0, |f| (2..12).contains(&f) || f >= 90).iter().map(|t| (t.0 * 25.0) as i32).collect::<Vec<_>>(), [2, 92]);
    }

    #[test]
    fn phrases_without_spaces_are_cut_inside() {
        let phrase = |p: [&str; 3]| Draft { text: p.concat(), first: 1.0, last: 2.0, letter: 2.0, pieces: vec![(0, 1.0), (p[0].len(), 1.6), (p[0].len() + p[1].len(), 2.0)], joined: false };
        let left = |p, t| since(vec![phrase(p)], t).pop().map(|w| (w.text, w.first, w.joined));
        assert_eq!(left(["แล้ว", "ลูก", "เห็บ"], 1.5), Some(("ลูกเห็บ".into(), 1.6, true)));
        assert_eq!(left(["我", "哋", "去"], 0.9), Some(("我哋去".into(), 1.0, false)));
        assert_eq!(left(["ก", "ิน", "ข้าว"], 1.5), Some(("ข้าว".into(), 2.0, true)));
        assert_eq!(left(["我", "哋", "。"], 1.9), None);
        assert_eq!(left(["안", "녕", "하"], 1.5), None);
    }

    #[test]
    fn sentences() {
        let s = style("ko");
        assert!(s.ends("했다.") && s.ends("はい。") && s.ends("뭐?»") && !s.ends("그래서,"));
        assert!(s.ends("ပါတယ်။") && s.ends("ነው።") && s.ends("ఉంది.'"));
        assert_eq!(Style { stop: None, ..style("th") }.stopped("ดีมาก,"), "ดีมาก");
        assert_eq!(s.stopped("그래서,"), "그래서.");
        assert_eq!(s.quoted("«네»".into()), "“네”");
        assert_eq!(style("fr").quoted("«oui»".into()), "«oui»");
        assert_eq!((capital("«hello"), capital("20th"), capital("네")), ("«Hello".into(), "20th".into(), "네".into()));
    }

    #[test]
    fn quotes_pair_up() {
        for (from, to) in [("Проект «Кто сверху", "Проект Кто сверху"), ("Фильм Одиссея» собрал", "Фильм Одиссея собрал"), ("фильм »Одиссея« собрал", "фильм «Одиссея» собрал"), ("сказал « да", "сказал да"), ("«Да», сказал он", "«Да», сказал он")] {
            let mut w = words(from);
            pair_quotes(&mut w);
            assert_eq!(w.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "), to);
        }
    }
}
