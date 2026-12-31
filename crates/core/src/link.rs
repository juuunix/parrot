//! Takes only the video ID out of a link. What the user typed stops here; everything after this uses the ID.

#[derive(Debug, PartialEq, Eq)]
pub enum BadLink { NotYoutube, Playlist }

/// A video ID is 11 characters: letters, digits, `-` and `_`.
pub fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn url_of(id: &str) -> String { format!("https://www.youtube.com/watch?v={id}") }

pub fn video_id(input: &str) -> Result<String, BadLink> {
    let s = input.trim();
    // The whole text must be one link. Characters that links don't use (spaces, Hangul) or a second link mean other text is mixed in
    let of_link = |b: u8| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b);
    if !s.bytes().all(of_link) || s.matches("://").count() > 1 { return Err(BadLink::NotYoutube); }
    let rest = match s.split_once("://") {
        Some((scheme, r)) if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") => r,
        Some(_) => return Err(BadLink::NotYoutube),
        None => s,
    };
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = path.split('#').next().unwrap_or("");
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let (first, second) = (parts.next(), parts.next());
    let param = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v);
    let host = host.to_ascii_lowercase();
    let id = match host.strip_suffix(":443").unwrap_or(&host) {
        "youtu.be" | "www.youtu.be" => first,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => match first {
            Some("watch") => param("v"),
            Some("shorts" | "live" | "embed" | "v") => second,
            Some("playlist") => return Err(BadLink::Playlist),
            _ => None,
        },
        _ => return Err(BadLink::NotYoutube),
    };
    match id {
        Some(id) if is_video_id(id) => Ok(id.to_string()),
        None if param("list").is_some() => Err(BadLink::Playlist),
        _ => Err(BadLink::NotYoutube),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_the_video() {
        for ok in ["https://www.youtube.com/watch?v=UWq0icuSTnw", "http://youtube.com/watch?app=desktop&v=UWq0icuSTnw&t=30s", "https://youtu.be/UWq0icuSTnw?si=abc",
            "https://www.youtube.com/watch?v=UWq0icuSTnw&list=PL123&index=3", "https://m.youtube.com/watch?v=UWq0icuSTnw#x", "https://www.youtube.com/shorts/UWq0icuSTnw?feature=share",
            "https://youtube.com/live/UWq0icuSTnw", "  youtube.com/watch?v=UWq0icuSTnw\n", "HTTPS://WWW.YouTube.com/watch?v=UWq0icuSTnw"] {
            assert_eq!(video_id(ok).as_deref(), Ok("UWq0icuSTnw"), "{ok}");
        }
    }

    #[test]
    fn refuses_everything_else() {
        for bad in ["", "안녕", "https://vimeo.com/123", "https://youtube.com.evil.com/watch?v=UWq0icuSTnw", "https://evil.com/youtube.com/watch?v=UWq0icuSTnw", "https://a@youtube.com/watch?v=UWq0icuSTnw",
            "https://www.youtube.com/@channel", "https://www.youtube.com/watch?v=short", "https://www.youtube.com/watch?v=--exec=rm-rf", "file://youtube.com/watch?v=UWq0icuSTnw", "https://youtu.be/UWq0icuSTnw;ls",
            // Links with other text mixed in
            "https://youtu.be/UWq0icuSTnw?si=abc 이거 봐 비밀번호 1234", "https://youtu.be/UWq0icuSTnw?si=abc\n회의 메모", "https://youtu.be/UWq0icuSTnw?si=abc\nhttps://youtu.be/kMfgVK1PxTc?si=def",
            "https://youtu.be/UWq0icuSTnw?si=abc,https://youtu.be/kMfgVK1PxTc", "https://www.youtube.com/watch?v=UWq0icuSTnw&t=30s memo", "https://youtu.be/UWq0icuSTnw/\t메모", "https://youtu.be/UWq0icuSTnw#x 이거", "https://youtu.be/UWq0icuSTnw?si=abc이거봐",
            "https://www.youtube.com/playlist?list=PL123 이거"] {
            assert_eq!(video_id(bad), Err(BadLink::NotYoutube), "{bad}");
        }
        for list in ["https://www.youtube.com/playlist?list=PL123", "https://www.youtube.com/watch?list=PL123"] { assert_eq!(video_id(list), Err(BadLink::Playlist)); }
    }
}
