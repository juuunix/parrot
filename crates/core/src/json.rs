//! Reads and writes JSON. Broken input returns an error and never panics.
use std::fmt::{self, Write};

const MAX_DEPTH: usize = 128;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    /// Keeps insertion order. If the input repeats a key, the last value wins.
    Obj(Vec<(String, Json)>),
}

#[derive(Debug, PartialEq)]
pub struct JsonError {
    pub at: usize,
    pub what: &'static str,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "JSON byte {}: {}", self.at, self.what)
    }
}

impl std::error::Error for JsonError {}

pub fn obj<const N: usize>(items: [(&str, Json); N]) -> Json {
    Json::Obj(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

macro_rules! from_num { ($($t:ty),*) => { $(impl From<$t> for Json { fn from(v: $t) -> Self { Json::Num(v as f64) } })* } }
from_num!(f64, f32, i64, u64, i32, u32, usize);
impl From<bool> for Json { fn from(v: bool) -> Self { Json::Bool(v) } }
impl From<&str> for Json { fn from(v: &str) -> Self { Json::Str(v.to_string()) } }
impl From<String> for Json { fn from(v: String) -> Self { Json::Str(v) } }
impl<T: Into<Json>> From<Option<T>> for Json { fn from(v: Option<T>) -> Self { v.map_or(Json::Null, Into::into) } }
impl<T: Into<Json>> From<Vec<T>> for Json { fn from(v: Vec<T>) -> Self { Json::Arr(v.into_iter().map(Into::into).collect()) } }

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self { Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v), _ => None }
    }
    pub fn str(&self, key: &str) -> Option<&str> { self.get(key)?.as_str() }
    pub fn num(&self, key: &str) -> Option<f64> { self.get(key)?.as_num() }
    pub fn as_str(&self) -> Option<&str> { if let Json::Str(s) = self { Some(s) } else { None } }
    pub fn as_num(&self) -> Option<f64> { if let Json::Num(n) = self { Some(*n) } else { None } }
    pub fn as_bool(&self) -> Option<bool> { if let Json::Bool(b) = self { Some(*b) } else { None } }
    pub fn as_arr(&self) -> Option<&[Json]> { if let Json::Arr(a) = self { Some(a) } else { None } }

    pub fn parse(text: &str) -> Result<Json, JsonError> {
        let mut p = Parser { text, at: 0 };
        let value = p.value(0)?;
        p.space();
        if p.at < text.len() { return Err(p.err("extra text after the value")); }
        Ok(value)
    }
}

/// Writes on one line. Newlines become `\n`, so values can be exchanged one per line.
impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(b) => write!(f, "{b}"),
            Json::Num(n) if !n.is_finite() => f.write_str("null"),
            Json::Num(n) => write!(f, "{n}"),
            Json::Str(s) => quote(f, s),
            Json::Arr(items) => {
                f.write_char('[')?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 { f.write_char(',')?; }
                    write!(f, "{v}")?;
                }
                f.write_char(']')
            }
            Json::Obj(items) => {
                f.write_char('{')?;
                for (i, (k, v)) in items.iter().enumerate() {
                    if i > 0 { f.write_char(',')?; }
                    quote(f, k)?;
                    write!(f, ":{v}")?;
                }
                f.write_char('}')
            }
        }
    }
}

fn quote(f: &mut fmt::Formatter, s: &str) -> fmt::Result {
    f.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            // Also escape the characters JavaScript reads as line breaks
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => write!(f, "\\u{:04x}", c as u32)?,
            c => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

struct Parser<'a> { text: &'a str, at: usize }

impl Parser<'_> {
    fn err(&self, what: &'static str) -> JsonError { JsonError { at: self.at, what } }
    fn peek(&self) -> Option<u8> { self.text.as_bytes().get(self.at).copied() }
    fn space(&mut self) { while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) { self.at += 1; } }
    fn eat(&mut self, c: u8) -> bool { let ok = self.peek() == Some(c); self.at += usize::from(ok); ok }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > MAX_DEPTH { return Err(self.err("nested too deeply")); }
        self.space();
        match self.peek() {
            Some(b'{') => {
                self.at += 1;
                let mut items: Vec<(String, Json)> = Vec::new();
                let mut index = std::collections::HashMap::new();
                self.space();
                if self.eat(b'}') { return Ok(Json::Obj(items)); }
                loop {
                    self.space();
                    if self.peek() != Some(b'"') { return Err(self.err("expected a name")); }
                    let key = self.string()?;
                    self.space();
                    if !self.eat(b':') { return Err(self.err("expected ':'")); }
                    let value = self.value(depth + 1)?;
                    match index.get(&key) {
                        Some(&i) => { let slot: &mut (String, Json) = &mut items[i]; slot.1 = value; }
                        None => { index.insert(key.clone(), items.len()); items.push((key, value)); }
                    }
                    self.space();
                    if self.eat(b'}') { return Ok(Json::Obj(items)); }
                    if !self.eat(b',') { return Err(self.err("expected ',' or '}'")); }
                }
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.eat(b']') { return Ok(Json::Arr(items)); }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    if self.eat(b']') { return Ok(Json::Arr(items)); }
                    if !self.eat(b',') { return Err(self.err("expected ',' or ']'")); }
                }
            }
            Some(b'"') => self.string().map(Json::Str),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => {
                for (word, value) in [("true", Json::Bool(true)), ("false", Json::Bool(false)), ("null", Json::Null)] {
                    if self.text.as_bytes()[self.at..].starts_with(word.as_bytes()) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                Err(self.err("expected a value"))
            }
        }
    }

    fn digits(&mut self) -> Result<(), JsonError> {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) { self.at += 1; }
        if start == self.at { Err(self.err("expected a digit")) } else { Ok(()) }
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.at;
        self.eat(b'-');
        if !self.eat(b'0') { self.digits()?; }
        if self.eat(b'.') { self.digits()?; }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if !self.eat(b'+') { self.eat(b'-'); }
            self.digits()?;
        }
        match self.text[start..self.at].parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Json::Num(n)),
            _ => Err(self.err("number too large")),
        }
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let start = self.at;
            while !matches!(self.peek(), None | Some(b'"' | b'\\' | 0..=0x1f)) { self.at += 1; }
            out.push_str(&self.text[start..self.at]);
            match self.peek() {
                Some(b'"') => { self.at += 1; return Ok(out); }
                Some(b'\\') => {
                    self.at += 1;
                    let c = self.peek().ok_or_else(|| self.err("string never ends"))?;
                    self.at += 1;
                    out.push(match c {
                        b'"' => '"', b'\\' => '\\', b'/' => '/',
                        b'b' => '\u{8}', b'f' => '\u{c}', b'n' => '\n', b'r' => '\r', b't' => '\t',
                        b'u' => self.unicode()?,
                        _ => return Err(self.err("unknown escape")),
                    });
                }
                Some(_) => return Err(self.err("control character in a string")),
                None => return Err(self.err("string never ends")),
            }
        }
    }

    fn hex(&mut self) -> Result<u32, JsonError> {
        let part = self.text.as_bytes().get(self.at..self.at + 4).filter(|p| p.iter().all(u8::is_ascii_hexdigit));
        let part = part.ok_or_else(|| self.err("expected four hex digits"))?;
        let n = part.iter().fold(0, |n, &b| n * 16 + (b as char).to_digit(16).unwrap_or(0));
        self.at += 4;
        Ok(n)
    }

    /// An unpaired surrogate becomes U+FFFD, so a title with a cut-off emoji doesn't make us reject the whole input.
    fn unicode(&mut self) -> Result<char, JsonError> {
        let high = self.hex()?;
        if (0xd800..0xdc00).contains(&high) && self.text.as_bytes()[self.at..].starts_with(b"\\u") {
            let back = self.at;
            self.at += 2;
            let low = self.hex()?;
            if (0xdc00..0xe000).contains(&low) {
                return Ok(char::from_u32(0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00)).unwrap_or('\u{fffd}'));
            }
            self.at = back;
        }
        Ok(char::from_u32(high).unwrap_or('\u{fffd}'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_korean_emoji_and_quotes() {
        let v = obj([("제목", "그는 \"뇌\"라고 했다 🧠\n\\ \u{1}".into()), ("길이", 1803.5.into()), ("큰 수", 1_798_000_000_123_i64.into()),
            ("목록", Json::Arr(vec![Json::Null, true.into(), Json::Arr(vec![]), obj([])]))]);
        let text = v.to_string();
        assert!(!text.contains('\n'));
        assert_eq!(Json::parse(&text), Ok(v));
    }

    #[test]
    fn reads_escapes() {
        assert_eq!(Json::parse(r#""\ud83e\udde0 \uac00\/""#), Ok("🧠 가/".into()));
        assert_eq!(Json::parse(r#""\ud83e끝""#), Ok("\u{fffd}끝".into()));
        assert_eq!(Json::parse(r#""\ud83e\u0041""#), Ok("\u{fffd}A".into()));
    }

    #[test]
    fn last_duplicate_wins() {
        assert_eq!(Json::parse(r#"{"a":1,"a":2}"#).unwrap().num("a"), Some(2.0));
    }

    #[test]
    fn broken_input_is_an_error_not_a_crash() {
        for bad in ["", " ", "{", "[1,", "[1,]", "{\"a\"}", "{\"a\":1,}", "\"끝", "\"\\", "\"\\u12", "\"\\u한글\"", "\"\\x\"", "01", "1.", "-", "1e", "1e999", "tru", "null null", "\"\t\"", "{a:1}", "가"] {
            assert!(Json::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Json::parse(&"[".repeat(1_000_000)).is_err());
        let good = r#"{"가":["🧠\ud83e\udde0",-1.5e3,{"나":null}]}"#;
        for (i, _) in good.char_indices() { assert!(Json::parse(&good[..i]).is_err()); }
    }
}
