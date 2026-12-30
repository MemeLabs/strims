// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Other sites' streams by the URLs people paste.

use strims_directory::embed::{EmbedService, validate_id};
use strims_proto::network::v1::directory::listing::Embed;

/// The longest text that is taken for a URL.
const MAX_URL_BYTES: usize = 2048;
/// The longest start time, as 12h34m56s.
const MAX_TIME_BYTES: usize = 16;
/// Pages of Twitch's that look like channels.
const TWITCH_PAGES: [&str; 5] = ["directory", "downloads", "search", "settings", "videos"];

/// The stream or video a Twitch, YouTube or AngelThump URL shows, if it is
/// one a directory takes. The scheme may be left out.
pub fn embed(text: &str) -> Option<Embed> {
    let text = text.trim();
    if text.len() > MAX_URL_BYTES {
        return None;
    }
    let url = match text.split_once("://") {
        Some((scheme, url))
            if ["http", "https"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s)) =>
        {
            url
        }
        _ => text,
    };
    let url = url.split('#').next()?;
    let (page, query) = url.split_once('?').unwrap_or((url, ""));
    let (host, path) = page.split_once('/').unwrap_or((page, ""));
    let host = host.to_ascii_lowercase();
    let path: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find_map(|(n, v)| (n == name).then_some(v))
    };
    let (service, id, timed) = match (host.as_str(), path.as_slice()) {
        ("twitch.tv" | "www.twitch.tv" | "m.twitch.tv", path) => match path {
            ["videos", id] => (EmbedService::TwitchVod, *id, true),
            [id] if !TWITCH_PAGES.iter().any(|p| id.eq_ignore_ascii_case(p)) => {
                (EmbedService::TwitchStream, *id, false)
            }
            _ => return None,
        },
        ("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com", path) => {
            match path {
                ["watch"] => (EmbedService::YouTube, param("v")?, true),
                ["embed" | "live", id] => (EmbedService::YouTube, *id, true),
                _ => return None,
            }
        }
        ("youtu.be", [id]) => (EmbedService::YouTube, *id, true),
        ("angelthump.com" | "www.angelthump.com", [id] | ["embed", id]) => {
            (EmbedService::AngelThump, *id, false)
        }
        ("player.angelthump.com", _) => (EmbedService::AngelThump, param("channel")?, false),
        _ => return None,
    };
    validate_id(service, id).ok()?;
    let time = param("t").filter(|t| timed && is_time(t));
    Some(Embed {
        service: service.as_proto(),
        id: id.to_owned(),
        query_params: time
            .map(|t| ("t".to_owned(), t.to_owned()))
            .into_iter()
            .collect(),
    })
}

/// Seconds, or a time as 1h2m3s.
fn is_time(t: &str) -> bool {
    (1..=MAX_TIME_BYTES).contains(&t.len())
        && t.starts_with(|c: char| c.is_ascii_digit())
        && t.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'h' | b'm' | b's'))
}

/// What an embed is, as "Twitch stream".
pub fn kind(embed: &Embed) -> &'static str {
    match EmbedService::from_proto(embed.service) {
        Some(EmbedService::AngelThump) => "AngelThump stream",
        Some(EmbedService::TwitchStream) => "Twitch stream",
        Some(EmbedService::TwitchVod) => "Twitch video",
        Some(EmbedService::YouTube) => "YouTube video",
        None => "stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Option<(&'static str, String, Option<String>)> {
        let e = embed(text)?;
        assert!(e.query_params.keys().all(|k| k == "t"), "{text}");
        Some((kind(&e), e.id.clone(), e.query_params.get("t").cloned()))
    }

    #[test]
    fn urls_name_their_streams() {
        for (url, kind, id, t) in [
            (
                "https://www.twitch.tv/psrngafk",
                "Twitch stream",
                "psrngafk",
                None,
            ),
            ("twitch.tv/psrngafk/", "Twitch stream", "psrngafk", None),
            (
                "https://m.twitch.tv/a_b?sr=a&t=5",
                "Twitch stream",
                "a_b",
                None,
            ),
            (
                "https://www.twitch.tv/videos/123456",
                "Twitch video",
                "123456",
                None,
            ),
            (
                "https://www.twitch.tv/videos/123456?t=1h2m3s",
                "Twitch video",
                "123456",
                Some("1h2m3s"),
            ),
            (
                "https://www.twitch.tv/videos/123456?filter=all&t=90s",
                "Twitch video",
                "123456",
                Some("90s"),
            ),
            (
                "HTTPS://Angelthump.com/Foo-1",
                "AngelThump stream",
                "Foo-1",
                None,
            ),
            ("angelthump.com/embed/foo", "AngelThump stream", "foo", None),
            (
                "https://player.angelthump.com/?autoplay=1&channel=foo",
                "AngelThump stream",
                "foo",
                None,
            ),
            (
                "https://www.youtube.com/watch?v=DDTGlyJVNVI",
                "YouTube video",
                "DDTGlyJVNVI",
                None,
            ),
            (
                "https://www.youtube.com/watch?list=x&v=DDTGlyJVNVI&t=42",
                "YouTube video",
                "DDTGlyJVNVI",
                Some("42"),
            ),
            (
                " https://youtu.be/DDTGlyJVNVI?si=x&t=42 ",
                "YouTube video",
                "DDTGlyJVNVI",
                Some("42"),
            ),
            (
                "https://music.youtube.com/watch?v=DDTGlyJVNVI",
                "YouTube video",
                "DDTGlyJVNVI",
                None,
            ),
            (
                "youtube.com/embed/DDTGlyJVNVI",
                "YouTube video",
                "DDTGlyJVNVI",
                None,
            ),
            (
                "https://www.youtube.com/live/DDTGlyJVNVI#c",
                "YouTube video",
                "DDTGlyJVNVI",
                None,
            ),
        ] {
            assert_eq!(
                parsed(url),
                Some((kind, id.to_owned(), t.map(str::to_owned))),
                "{url}"
            );
        }
    }

    #[test]
    fn other_text_is_no_stream() {
        for text in [
            "",
            "ferret",
            "://",
            "https://",
            "twitch.tv",
            "https://twitch.tv/",
            "https://www.twitch.tv/directory",
            "https://www.twitch.tv/videos",
            "https://www.twitch.tv/videos/abc",
            "https://www.twitch.tv/a/b/c",
            "https://clips.twitch.tv/SomeClip",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/@channel",
            "javascript://twitch.tv/foo",
            "https://example.com/?u=twitch.tv/foo",
            "https://twitch.tv.example.com/foo",
            "https://nottwitch.tv/foo",
            "https://twitch.tv@example.com/foo",
            "https://example.com\\@twitch.tv/foo",
            "https://twitch.tv/../foo",
            "https://twitch.tv//foo",
            "https://twitch.tv/foo%2f..",
            "https://twitch.tv/föö",
            "https://twitch.tv/foo\nbar",
            "https://angelthump.com/<b>x</b>",
            "https://youtu.be/DDTGlyJVNVI&x=1",
            "é://é/é?é=é&é#é",
        ] {
            assert_eq!(parsed(text), None, "{text}");
        }
        let long = format!("https://twitch.tv/foo?{}", "a".repeat(MAX_URL_BYTES));
        assert_eq!(parsed(&long), None);
    }

    #[test]
    fn a_time_of_another_form_is_dropped() {
        for t in ["", "x", "h1", "1;2", "1%26v=x", "é", "12345678901234567"] {
            let url = format!("https://youtu.be/DDTGlyJVNVI?t={t}");
            assert_eq!(
                parsed(&url),
                Some(("YouTube video", "DDTGlyJVNVI".into(), None)),
                "{t}"
            );
        }
    }
}
