// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Listings that are other sites' streams.

use strims_proto::network::v1::directory::listing::embed::Service;
use strims_proto::network::v1::directory::{Listing, listing};

/// The host the sites' players are told they are embedded in.
pub const PARENT: &str = "strims.gg";

/// The page that shows an embedded listing, to open in a browser.
pub fn embed_url(listing: &Listing) -> Option<String> {
    let (service, id, start) = parts(listing)?;
    let at = |sep: char, time: &dyn Fn(u32) -> String| {
        start.map_or_else(String::new, |s| format!("{sep}t={}", time(s)))
    };
    Some(match service {
        Service::DirectoryListingEmbedServiceAngelthump => format!("https://angelthump.com/{id}"),
        Service::DirectoryListingEmbedServiceTwitchStream => format!("https://www.twitch.tv/{id}"),
        Service::DirectoryListingEmbedServiceTwitchVod => {
            format!("https://www.twitch.tv/videos/{id}{}", at('?', &clock))
        }
        Service::DirectoryListingEmbedServiceYoutube => {
            let at = at('&', &|s| format!("{s}s"));
            format!("https://www.youtube.com/watch?v={id}{at}")
        }
        Service::DirectoryListingEmbedServiceUndefined => return None,
    })
}

/// The site's player alone, starting where the listing does.
pub fn player_url(listing: &Listing) -> Option<String> {
    let (service, id, start) = parts(listing)?;
    let at = |name: &str, time: &dyn Fn(u32) -> String| {
        start.map_or_else(String::new, |s| format!("&{name}={}", time(s)))
    };
    Some(match service {
        Service::DirectoryListingEmbedServiceAngelthump => {
            format!("https://player.angelthump.com/?channel={id}")
        }
        Service::DirectoryListingEmbedServiceTwitchStream => {
            format!("https://player.twitch.tv/?channel={id}&parent={PARENT}")
        }
        Service::DirectoryListingEmbedServiceTwitchVod => format!(
            "https://player.twitch.tv/?video=v{id}&parent={PARENT}{}",
            at("time", &clock)
        ),
        Service::DirectoryListingEmbedServiceYoutube => format!(
            "https://www.youtube-nocookie.com/embed/{id}?autoplay=1{}",
            at("start", &|s| s.to_string())
        ),
        Service::DirectoryListingEmbedServiceUndefined => return None,
    })
}

/// A listing's service, its id there and the second it starts at.
fn parts(listing: &Listing) -> Option<(Service, &str, Option<u32>)> {
    let Some(listing::Content::Embed(embed)) = &listing.content else {
        return None;
    };
    // An id goes into a URL's path: only what every service's ids hold.
    let known = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if embed.id.is_empty() || !embed.id.bytes().all(known) {
        return None;
    }
    let start = ["t", "start", "time"]
        .into_iter()
        .find_map(|k| embed.query_params.get(k))
        .and_then(|t| seconds(t))
        .filter(|s| *s > 0);
    Some((embed.service(), &embed.id, start))
}

/// A time as the sites' links write it: `90`, `90s` or `1h2m3s`.
fn seconds(text: &str) -> Option<u32> {
    let mut total = 0u32;
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|c: char| !c.is_ascii_digit());
        let (number, unit) = rest.split_at_checked(end.unwrap_or(rest.len()))?;
        let mut unit = unit.chars();
        let scale = match unit.next() {
            Some('h') => 3600,
            Some('m') => 60,
            Some('s') | None => 1,
            Some(_) => return None,
        };
        total = total.checked_add(number.parse::<u32>().ok()?.checked_mul(scale)?)?;
        rest = unit.as_str();
    }
    (!text.is_empty()).then_some(total)
}

fn clock(secs: u32) -> String {
    format!("{}h{}m{}s", secs / 3600, secs / 60 % 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embed(service: Service, id: &str, params: &[(&str, &str)]) -> Listing {
        Listing {
            content: Some(listing::Content::Embed(listing::Embed {
                service: service.into(),
                id: id.into(),
                query_params: params
                    .iter()
                    .map(|(k, v)| ((*k).into(), (*v).into()))
                    .collect(),
            })),
        }
    }

    #[test]
    fn embed_ids_cant_reshape_the_url() {
        let youtube = Service::DirectoryListingEmbedServiceYoutube;
        assert_eq!(
            embed_url(&embed(youtube, "dQw4-_", &[])).as_deref(),
            Some("https://www.youtube.com/watch?v=dQw4-_")
        );
        for id in ["", "a/b", "a&b=c", "../x"] {
            assert_eq!(embed_url(&embed(youtube, id, &[])), None, "{id}");
            assert_eq!(player_url(&embed(youtube, id, &[])), None, "{id}");
        }
    }

    #[test]
    fn players_start_where_the_listing_does() {
        let youtube = Service::DirectoryListingEmbedServiceYoutube;
        let vod = Service::DirectoryListingEmbedServiceTwitchVod;
        let url = |service, params| player_url(&embed(service, "7", params)).unwrap_or_default();
        assert_eq!(
            url(youtube, &[("t", "1h2m3s")]),
            "https://www.youtube-nocookie.com/embed/7?autoplay=1&start=3723"
        );
        assert_eq!(
            url(vod, &[("t", "3723")]),
            "https://player.twitch.tv/?video=v7&parent=strims.gg&time=1h2m3s"
        );
        for (params, start) in [
            (&[("t", "90s")][..], Some(90)),
            (&[("start", "90")], Some(90)),
            (&[("t", "2m")], Some(120)),
            (&[("t", "0")], None),
            (&[("t", "")], None),
            (&[("t", "1&list=x")], None),
            (&[("t", "m")], None),
            (&[("t", "99999999h")], None),
            (&[("list", "x")], None),
        ] {
            let listing = embed(youtube, "7", params);
            assert_eq!(parts(&listing).and_then(|p| p.2), start, "{params:?}");
        }
        let twitch = Service::DirectoryListingEmbedServiceTwitchStream;
        assert_eq!(
            url(twitch, &[("t", "5")]),
            "https://player.twitch.tv/?channel=7&parent=strims.gg"
        );
        assert_eq!(
            embed_url(&embed(vod, "7", &[("t", "61")])).as_deref(),
            Some("https://www.twitch.tv/videos/7?t=0h1m1s")
        );
    }
}
