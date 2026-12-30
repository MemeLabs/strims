// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Listings that are other sites' streams.

use strims_proto::network::v1::directory::{Listing, listing};

/// The page that shows an embedded listing, to open in a browser.
pub fn embed_url(listing: &Listing) -> Option<String> {
    use strims_proto::network::v1::directory::listing::embed::Service;
    let Some(listing::Content::Embed(embed)) = &listing.content else {
        return None;
    };
    // An id goes into a URL's path: only what every service's ids hold.
    if embed.id.is_empty()
        || !embed
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let id = &embed.id;
    match embed.service() {
        Service::DirectoryListingEmbedServiceAngelthump => {
            Some(format!("https://angelthump.com/{id}"))
        }
        Service::DirectoryListingEmbedServiceTwitchStream => {
            Some(format!("https://www.twitch.tv/{id}"))
        }
        Service::DirectoryListingEmbedServiceTwitchVod => {
            Some(format!("https://www.twitch.tv/videos/{id}"))
        }
        Service::DirectoryListingEmbedServiceYoutube => {
            Some(format!("https://www.youtube.com/watch?v={id}"))
        }
        Service::DirectoryListingEmbedServiceUndefined => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_ids_cant_reshape_the_url() {
        let embed = |id: &str| Listing {
            content: Some(listing::Content::Embed(listing::Embed {
                service: 4,
                id: id.into(),
                ..Default::default()
            })),
        };
        assert_eq!(
            embed_url(&embed("dQw4-_")).as_deref(),
            Some("https://www.youtube.com/watch?v=dQw4-_")
        );
        for id in ["", "a/b", "a&b=c", "../x"] {
            assert_eq!(embed_url(&embed(id)), None, "{id}");
        }
    }
}
