// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile's networks, as the network watch gives them.

use std::collections::BTreeMap;

use prost::Message;
use strims_proto::network::v1::{Network, network_event};
use strims_proto::r#type::{Certificate, CertificateBody, Image};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub network: Network,
    pub peer_count: u32,
    /// Its name and key, from its root certificate.
    pub name: String,
    pub key: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Networks {
    items: BTreeMap<u64, Item>,
    pub icons: BTreeMap<u64, Image>,
    /// The ids the user put in order.
    order: Vec<u64>,
}

impl Networks {
    pub fn apply(&mut self, event: network_event::Body) {
        use network_event::Body;
        match event {
            Body::NetworkStart(start) => {
                if let Some(network) = start.network {
                    self.put(network, start.peer_count);
                }
            }
            Body::NetworkStop(stop) => {
                self.items.remove(&stop.network_id);
                self.icons.remove(&stop.network_id);
            }
            Body::NetworkPeerCountUpdate(update) => {
                if let Some(item) = self.items.get_mut(&update.network_id) {
                    item.peer_count = update.peer_count;
                }
            }
            Body::UiConfigUpdate(config) => self.order = config.network_display_order,
            Body::NetworkUpdate(network) => {
                let peers = self.items.get(&network.id).map_or(0, |i| i.peer_count);
                self.put(network, peers);
            }
        }
    }

    fn put(&mut self, network: Network, peer_count: u32) {
        let root = network.certificate.as_ref().and_then(root);
        let (name, key) = root.map_or_else(Default::default, |r| (one_line(&r.subject), r.key));
        let item = Item {
            peer_count,
            name,
            key,
            network,
        };
        self.items.insert(item.network.id, item);
    }

    pub fn set_order(&mut self, order: Vec<u64>) {
        self.order = order;
    }

    /// The ids the user put in order, some of which may be gone.
    pub fn order(&self) -> &[u64] {
        &self.order
    }

    /// The networks in the user's order, then those it doesn't name by id.
    pub fn ordered(&self) -> Vec<&Item> {
        let mut items: Vec<&Item> = self.items.values().collect();
        items.sort_by_key(|i| {
            let id = i.network.id;
            let at = self.order.iter().position(|&o| o == id);
            (at.unwrap_or(usize::MAX), id)
        });
        items
    }

    /// The networks' ids, in order.
    pub fn ids(&self) -> Vec<u64> {
        self.ordered().iter().map(|i| i.network.id).collect()
    }

    /// The order with the network `id` put before the network `target`, or
    /// after it.
    pub fn placed(&self, id: u64, target: u64, after: bool) -> Vec<u64> {
        let ids = self.ids();
        if id == target || !ids.contains(&id) {
            return ids;
        }
        let mut order: Vec<u64> = ids.iter().copied().filter(|&i| i != id).collect();
        let Some(at) = order.iter().position(|&i| i == target) else {
            return ids;
        };
        order.insert(at + usize::from(after), id);
        order
    }

    /// The order with the network `id` one place down, or up.
    pub fn shifted(&self, id: u64, down: bool) -> Vec<u64> {
        let mut ids = self.ids();
        let to = ids
            .iter()
            .position(|&i| i == id)
            .and_then(|at| Some((at, if down { at + 1 } else { at.checked_sub(1)? })));
        if let Some((at, to)) = to.filter(|(_, to)| *to < ids.len()) {
            ids.swap(at, to);
        }
        ids
    }

    pub fn by_key(&self, key: &[u8]) -> Option<&Item> {
        self.items.values().find(|i| i.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Text others chose, its line breaks and runs of spaces made one space: a
/// label limits the lines of each paragraph, not of them all. Marks that
/// would turn the text after it around go.
pub fn one_line(text: &str) -> String {
    let turns = |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.replace(turns, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The body of the last certificate in the chain, which names the network.
pub fn root(cert: &Certificate) -> Option<CertificateBody> {
    let mut cert = cert;
    while let Some(parent) = &cert.parent {
        cert = parent;
    }
    CertificateBody::decode(cert.body.as_slice()).ok()
}

#[cfg(test)]
mod tests {
    use strims_proto::network::v1::network_event::{Body, NetworkStart};

    use super::*;

    #[test]
    fn text_cant_turn_what_follows_it_around() {
        assert_eq!(one_line("a \u{202e}b\u{2069}\n c"), "a b c");
        assert_eq!(one_line("שלום 👩\u{200d}🚀"), "שלום 👩\u{200d}🚀");
    }

    #[test]
    fn networks_move_in_the_order() {
        let mut n = Networks::default();
        for id in 1..=4 {
            n.apply(Body::NetworkStart(NetworkStart {
                network: Some(Network {
                    id,
                    ..Default::default()
                }),
                peer_count: 0,
            }));
        }
        assert_eq!(n.placed(1, 3, false), [2, 1, 3, 4]);
        assert_eq!(n.placed(1, 3, true), [2, 3, 1, 4]);
        assert_eq!(n.placed(4, 1, false), [4, 1, 2, 3]);
        assert_eq!(n.placed(3, 4, true), [1, 2, 4, 3]);
        assert_eq!(n.placed(2, 2, true), [1, 2, 3, 4]);
        assert_eq!(n.placed(9, 2, true), [1, 2, 3, 4]);
        assert_eq!(n.placed(2, 9, true), [1, 2, 3, 4]);
        assert_eq!(n.shifted(2, true), [1, 3, 2, 4]);
        assert_eq!(n.shifted(2, false), [2, 1, 3, 4]);
        assert_eq!(n.shifted(1, false), [1, 2, 3, 4]);
        assert_eq!(n.shifted(4, true), [1, 2, 3, 4]);
    }
}
