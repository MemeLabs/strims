// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A directory watch's listings.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use strims_proto::network::v1::directory::frontend_watch_listings_response::{Event, event};
use strims_proto::network::v1::directory::{Listing, Network, NetworkListingsItem, listing};

/// The listings by network id, then listing id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listings {
    pub networks: BTreeMap<u64, (Network, BTreeMap<u64, NetworkListingsItem>)>,
}

impl Listings {
    /// Applies a watch's events in order.
    pub fn apply(&mut self, events: Vec<Event>) {
        for e in events {
            match e.event {
                Some(event::Event::Change(c)) => {
                    let Some(listings) = c.listings else { continue };
                    let Some(network) = listings.network else {
                        continue;
                    };
                    let (_, items) = self
                        .networks
                        .entry(network.id)
                        .or_insert_with(|| (network, BTreeMap::new()));
                    items.extend(listings.listings.into_iter().map(|l| (l.id, l)));
                }
                Some(event::Event::Unpublish(u)) => {
                    if let Some((_, items)) = self.networks.get_mut(&u.network_id) {
                        items.remove(&u.listing_id);
                    }
                }
                Some(event::Event::UserCountChange(c)) => {
                    if let Some(item) = self
                        .networks
                        .get_mut(&c.network_id)
                        .and_then(|(_, items)| items.get_mut(&c.listing_id))
                    {
                        item.user_count = c.user_count;
                        item.recent_user_count = c.recent_user_count;
                    }
                }
                None => {}
            }
        }
    }

    /// The streams and embeds, the most watched first.
    pub fn watchable(&self) -> Vec<(&Network, &NetworkListingsItem)> {
        let mut items: Vec<_> = self
            .networks
            .values()
            .flat_map(|(n, items)| items.values().map(move |i| (n, i)))
            .filter(|(_, i)| {
                matches!(
                    i.listing.as_ref().and_then(|l| l.content.as_ref()),
                    Some(listing::Content::Media(_) | listing::Content::Embed(_))
                )
            })
            .collect();
        items.sort_by_key(|(_, i)| (Reverse(i.user_count), i.id));
        items
    }

    /// The chat rooms by network.
    pub fn rooms(&self) -> Vec<(&Network, Vec<Room>)> {
        self.networks
            .values()
            .filter_map(|(n, items)| {
                let rooms: Vec<Room> = items.values().filter_map(Room::from_item).collect();
                (!rooms.is_empty()).then_some((n, rooms))
            })
            .collect()
    }
}

/// A listed chat room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub key: Vec<u8>,
    pub name: String,
    pub user_count: u32,
}

impl Room {
    fn from_item(item: &NetworkListingsItem) -> Option<Room> {
        let Some(listing::Content::Chat(chat)) = item.listing.as_ref()?.content.as_ref() else {
            return None;
        };
        Some(Room {
            key: chat.key.clone(),
            name: chat.name.clone(),
            user_count: item.user_count,
        })
    }
}

/// Whether a search for `query` finds the item: its title, channel or a
/// tag holds the query, in any case.
pub fn matches(item: &NetworkListingsItem, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    item.snippet.as_ref().is_some_and(|s| {
        [&s.title, &s.channel_name, &s.description]
            .into_iter()
            .chain(&s.tags)
            .any(|t| t.to_lowercase().contains(&query))
    })
}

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

/// `n` as the tiles show it: 999, 1.2K, 3M.
pub fn format_count(n: u64) -> String {
    let (unit, suffix) = match n {
        0..1_000 => return n.to_string(),
        1_000..1_000_000 => (1_000, "K"),
        _ => (1_000_000, "M"),
    };
    let tenths = n * 10 / unit;
    if tenths.is_multiple_of(10) {
        format!("{}{suffix}", tenths / 10)
    } else {
        format!("{}.{}{suffix}", tenths / 10, tenths % 10)
    }
}

#[cfg(test)]
mod tests {
    use strims_proto::network::v1::directory::NetworkListings;
    use strims_proto::network::v1::directory::frontend_watch_listings_response::{
        Change, Unpublish, UserCountChange,
    };

    use super::*;

    fn item(id: u64, users: u32, content: listing::Content) -> NetworkListingsItem {
        NetworkListingsItem {
            id,
            user_count: users,
            listing: Some(Listing {
                content: Some(content),
            }),
            ..Default::default()
        }
    }

    fn media() -> listing::Content {
        listing::Content::Media(listing::Media::default())
    }

    fn change(network: u64, listings: Vec<NetworkListingsItem>) -> Event {
        Event {
            event: Some(event::Event::Change(Change {
                listings: Some(NetworkListings {
                    network: Some(Network {
                        id: network,
                        ..Default::default()
                    }),
                    listings,
                }),
            })),
        }
    }

    #[test]
    fn events_fold_in_order_and_the_most_watched_come_first() {
        let chat = listing::Content::Chat(listing::Chat {
            key: vec![1],
            name: "room".into(),
        });
        let mut l = Listings::default();
        l.apply(vec![
            change(1, vec![item(1, 0, media()), item(2, 5, media())]),
            change(2, vec![item(3, 5, media()), item(4, 9, chat)]),
            Event {
                event: Some(event::Event::UserCountChange(UserCountChange {
                    network_id: 1,
                    listing_id: 1,
                    user_count: 7,
                    recent_user_count: 7,
                })),
            },
        ]);
        let ids = |l: &Listings| l.watchable().iter().map(|(_, i)| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&l), [1, 2, 3]);
        assert_eq!(l.rooms().len(), 1);
        l.apply(vec![Event {
            event: Some(event::Event::Unpublish(Unpublish {
                network_id: 1,
                listing_id: 2,
            })),
        }]);
        assert_eq!(ids(&l), [1, 3]);
    }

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

    #[test]
    fn counts_shorten() {
        for (n, s) in [
            (0, "0"),
            (999, "999"),
            (1000, "1K"),
            (1234, "1.2K"),
            (2_500_000, "2.5M"),
        ] {
            assert_eq!(format_count(n), s);
        }
    }
}
