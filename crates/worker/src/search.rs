//! Searches titles, channel names and what was said. Ignores spacing and case.
use crate::script::Script;
use crate::text::QUIET_TEXT;
use parrot_core::json::{obj, Json};

/// How many characters to show before and after a match
const BEFORE: usize = 40;
const AFTER: usize = 80;

/// macOS may store Hangul as separate consonants and vowels. If the two combine, returns the combined character.
fn joined(last: u32, n: u32) -> Option<u32> {
    match last {
        0x1100..=0x1112 if (0x1161..=0x1175).contains(&n) => Some(0xAC00 + ((last - 0x1100) * 21 + (n - 0x1161)) * 28),
        0xAC00..=0xD7A3 if (last - 0xAC00).is_multiple_of(28) && (0x11A8..=0x11C2).contains(&n) => Some(last + (n - 0x11A7)),
        _ => None,
    }
}

/// Combines Hangul that was stored in separate parts.
fn compose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last: Option<u32> = None;
    for c in text.chars() {
        let n = c as u32;
        let join = last.and_then(|l| joined(l, n));
        if join.is_some() { out.pop(); }
        let n = join.unwrap_or(n);
        out.push(char::from_u32(n).unwrap_or(c));
        last = Some(n);
    }
    out
}

/// Text ready for comparing: Hangul combined, spaces removed, lowercased
pub fn fold(text: &str) -> String { let mut out = String::new(); fold_into(&mut out, text); out }

/// Whether this is a vowel or final consonant that can combine with the character before it
fn joins(c: char) -> bool { matches!(c as u32, 0x1161..=0x1175 | 0x11A8..=0x11C2) }

/// Bytes that can't be copied as they are: whitespace, uppercase, and first bytes of characters other than Hangul syllables (U+AC00 to U+D7FF).
/// Hangul syllables, lowercase letters, digits and symbols need no change, so they are copied.
const STOPS: [bool; 256] = {
    let mut stops = [false; 256];
    let mut b = 0;
    while b < 256 {
        stops[b] = matches!(b, 9..=13 | 0x20 | 0x41..=0x5a | 0xc0..=0xea | 0xee..=0xff);
        b += 1;
    }
    stops
};

/// Fills `out` with the same text as `fold`. Every search converts whole transcripts, so runs that need no change are copied at once.
fn fold_into(out: &mut String, text: &str) {
    out.clear();
    out.reserve(text.len());
    let bytes = text.as_bytes();
    let put = |out: &mut String, c: char| if !c.is_whitespace() { out.extend(c.to_lowercase()) };
    // `from` up to `at` is text to copy as it is
    let (mut from, mut at) = (0, 0);
    loop {
        while bytes.get(at).is_some_and(|b| !STOPS[*b as usize]) { at += 1; }
        let Some(&b) = bytes.get(at) else { break };
        match b {
            9..=13 | b' ' => { out.push_str(&text[from..at]); at += 1; from = at; }
            b'A'..=b'Z' => { out.push_str(&text[from..at]); out.push(b.to_ascii_lowercase() as char); at += 1; from = at; }
            // U+AC00 to U+AFFF are Hangul syllables too
            0xea if bytes.get(at + 1).is_some_and(|n| *n >= 0xb0) => at += 3,
            _ => {
                // Hangul stored in parts (from U+1100) may combine with the character before, so go back to that one
                if b == 0xe1 && at > from { at -= 1; while !text.is_char_boundary(at) { at -= 1; } }
                out.push_str(&text[from..at]);
                // Go one character at a time. Hold a character while the next one may combine with it
                let mut held: Option<char> = None;
                let mut rest = text[at..].chars().peekable();
                let start = at;
                // The first character always needs this path. After that, leave it once characters can be copied again
                while let Some(c) = rest.next_if(|c| at == start || held.is_some() || !c.is_ascii() && !matches!(c, '가'..='\u{d7ff}')) {
                    at += c.len_utf8();
                    let c = held.take().and_then(|h| match joined(h as u32, c as u32).and_then(char::from_u32) { Some(one) => Some(one), None => { put(out, h); None } }).unwrap_or(c);
                    if rest.peek().is_some_and(|n| joins(*n)) { held = Some(c); } else { put(out, c); }
                }
                from = at;
            }
        }
    }
    out.push_str(&text[from..]);
}

/// Splits the text at the first match into before, match and after.
fn split(text: &str, needle: &str) -> Option<(String, String, String)> {
    let text: Vec<char> = compose(text).chars().collect();
    let (mut folded, mut from) = (String::new(), Vec::new());
    for (i, c) in text.iter().enumerate().filter(|(_, c)| !c.is_whitespace()) {
        for l in c.to_lowercase() { folded.push(l); from.resize(folded.len(), i); }
    }
    let at = folded.find(needle)?;
    let (start, end) = (from[at], from[at + needle.len() - 1] + 1);
    let line = |s: &[char]| s.iter().map(|c| if c.is_whitespace() { ' ' } else { *c }).collect::<String>();
    let mut before = line(&text[start.saturating_sub(BEFORE)..start]);
    if start > BEFORE { before.insert(0, '…'); }
    let mut after = line(&text[end..text.len().min(end + AFTER)]);
    if end + AFTER < text.len() { after.push('…'); }
    Some((before, line(&text[start..end]), after))
}

/// Matches in this transcript. `count` is the number of matches in the text; only the first `most` paragraphs are shown. `None` if nothing matches anywhere.
/// `needle` must already be converted with `fold`.
pub fn look(s: &Script, needle: &str, most: usize) -> Option<(usize, Vec<Json>)> {
    if needle.is_empty() { return None; }
    let (mut count, mut shown, mut hits, mut folded) = (0, 0, Vec::new(), String::new());
    // If the search has a Hangul syllable, a paragraph without that character can't match, so skip it unconverted.
    // Paragraphs with Hangul stored in parts (first byte E1) have to be combined before we can tell
    let hint = needle.chars().find(|c| matches!(c, '가'..='힣'));
    let without = |text: &str| hint.is_some_and(|h| !text.contains(h) && !text.as_bytes().contains(&0xe1));
    for (i, p) in s.paras.iter().enumerate().filter(|(_, p)| p.text != QUIET_TEXT && !without(&p.text)) {
        fold_into(&mut folded, &p.text);
        let found = folded.matches(needle).count();
        if found == 0 { continue; }
        count += found;
        shown += 1;
        if shown > most { continue; }
        let Some((before, word, after)) = split(&p.text, needle) else { continue };
        hits.push(obj([("para", i.into()), ("at", p.at.into()), ("before", before.into()), ("word", word.into()), ("after", after.into())]));
    }
    if count == 0 && !fold(&s.head.title).contains(needle) && !fold(&s.head.channel).contains(needle) { return None; }
    Some((count, hits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Para;

    #[test]
    fn ignores_spaces_case_and_how_hangul_is_stored() {
        assert_eq!(fold("전기 요금\n이 GPT-4 Å"), "전기요금이gpt-4å");
        // The way macOS stores the same kind of Hangul text in parts
        assert_eq!(fold("\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af} \u{1100}\u{1161}\u{11b9}"), "한글값");
        for odd in ["", "ㅎㅏㄴ", "\u{1161}\u{11ab}", "가\u{11ab}\u{11ab}", "🧠e\u{301}"] { fold(odd); }
    }

    /// The fast code always gives the same text as simple code that converts one character at a time.
    #[test]
    fn folds_the_same_as_the_plain_way() {
        let slow = |text: &str| compose(text).chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
        let letters: Vec<char> = "aZ9 .\n\t\u{b}가각힣갛개\u{1100}\u{1112}\u{1161}\u{1175}\u{11a8}\u{11c2}\u{11ab}\u{1113}\u{10a0}\u{1f08}\u{3000}\u{a0}\u{2028}İßÅé\u{301}🧠\u{d7a4}\u{d7fb}\u{a960}\u{abff}\u{e000}中".chars().collect();
        // Shuffled in a fixed order, so every run sees the same text
        let mut seed = 7u64;
        let mut next = || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
        for _ in 0..20_000 {
            let text: String = (0..next() % 9).map(|_| letters[next() % letters.len()]).collect();
            assert_eq!(fold(&text), slow(&text), "{text:?}");
        }
    }

    #[test]
    fn shows_where_it_was_said() {
        let para = |at, text: &str| Para { at, text: text.into() };
        let head = crate::script::Head { title: "전력 이야기".into(), channel: "KBS 뉴스".into(), ..Default::default() };
        let s = Script { head, paras: vec![para(1.0, "처음"), para(192.0, "그래서 전기\n요금이 올랐고 전기 요금이 또"), para(200.0, QUIET_TEXT), para(300.0, "전기요금!")] };
        let (count, hits) = look(&s, &fold("전기요금"), 1).unwrap();
        assert_eq!((count, hits.len()), (3, 1));
        let h = &hits[0];
        assert_eq!((h.num("para"), h.num("at"), h.str("before"), h.str("word"), h.str("after")), (Some(1.0), Some(192.0), Some("그래서 "), Some("전기 요금"), Some("이 올랐고 전기 요금이 또")));
        assert_eq!(look(&s, &fold("kbs뉴스"), 5).unwrap().0, 0, "채널 이름으로도 찾는다");
        for none in ["없는 말", " ", "말없음"] { assert!(look(&s, &fold(none), 5).is_none(), "{none}"); }
        // Text stored in parts can be found, and so can a search typed in parts
        let split_up = Script { paras: vec![para(5.0, "\u{110c}\u{1165}\u{11ab}\u{1100}\u{1175} 요금")], ..Script::default() };
        assert_eq!(look(&split_up, &fold("전기요금"), 5).unwrap().0, 1);
        assert_eq!(look(&s, &fold("\u{110c}\u{1165}\u{11ab}\u{1100}\u{1175}요금"), 5).unwrap().0, 3);
    }

    #[test]
    fn long_sentences_are_cut() {
        let text = format!("{}İ가운데{}", "가".repeat(100), "나".repeat(200));
        let (before, word, after) = split(&text, &fold("가운데")).unwrap();
        assert!(before.starts_with('…') && before.ends_with('İ') && word == "가운데" && after.chars().count() == AFTER + 1);
    }
}
