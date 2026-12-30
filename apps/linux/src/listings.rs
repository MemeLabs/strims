// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A directory watch's listings.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use strims_proto::network::v1::directory::frontend_watch_listings_response::{Event, event};
use strims_proto::network::v1::directory::{
    Network, NetworkListings, NetworkListingsItem, listing,
};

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
                    if let Some(listings) = c.listings {
                        self.add(listings);
                    }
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

    /// Adds a network's listings, over those of the same ids.
    pub fn add(&mut self, listings: NetworkListings) {
        let Some(network) = listings.network else {
            return;
        };
        let (_, items) = self
            .networks
            .entry(network.id)
            .or_insert_with(|| (network, BTreeMap::new()));
        items.extend(listings.listings.into_iter().map(|l| (l.id, l)));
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

/// Whether a search for `query` finds the item: its title or channel holds
/// the query, in any case.
pub fn matches(item: &NetworkListingsItem, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    !query.is_empty()
        && item.snippet.as_ref().is_some_and(|s| {
            [&s.title, &s.channel_name]
                .into_iter()
                .any(|t| t.to_lowercase().contains(&query))
        })
}

/// `n` as the tiles show it, rounded to a tenth: 999, 1.3K, 3M, 1,200B.
pub fn format_count(n: u64) -> String {
    let (unit, suffix) = match n {
        0..1_000 => return n.to_string(),
        1_000..1_000_000 => (1_000, "K"),
        1_000_000..1_000_000_000 => (1_000_000, "M"),
        _ => (1_000_000_000, "B"),
    };
    let tenths = n.saturating_add(unit / 20) / (unit / 10);
    let mut out = grouped(tenths / 10);
    if !tenths.is_multiple_of(10) {
        out.push_str(&format!(".{}", tenths % 10));
    }
    out + suffix
}

/// `n` with commas between its thousands.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use strims_proto::network::v1::directory::frontend_watch_listings_response::{
        Change, Unpublish, UserCountChange,
    };
    use strims_proto::network::v1::directory::{Listing, ListingSnippet};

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
    fn counts_round_to_a_tenth() {
        for (n, s) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (1_049, "1K"),
            (1_250, "1.3K"),
            (2_500_000, "2.5M"),
            (999_999, "1,000K"),
            (999_949, "999.9K"),
            (1_250_000_000, "1.3B"),
            (1_234_500_000_000, "1,234.5B"),
            (u64::MAX, "18,446,744,073.7B"),
        ] {
            assert_eq!(format_count(n), s);
        }
    }

    #[test]
    fn a_search_finds_titles_and_channels() {
        let mut found = item(1, 0, media());
        assert!(!matches(&found, "undefined"));
        found.snippet = Some(ListingSnippet {
            title: "Ferret (cam)".into(),
            channel_name: "Émile".into(),
            description: "hidden".into(),
            ..Default::default()
        });
        for (query, is) in [
            ("ferret", true),
            (" (CAM) ", true),
            ("émile", true),
            ("hidden", false),
            ("", false),
            (" ", false),
        ] {
            assert_eq!(matches(&found, query), is, "{query}");
        }
    }
}
