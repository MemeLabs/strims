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
        let (name, key) = root.map_or_else(Default::default, |r| (r.subject, r.key));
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

    /// The order with the network `id` moved to where `before` is.
    pub fn moved(&self, id: u64, before: u64) -> Vec<u64> {
        let mut ids: Vec<u64> = self.ordered().iter().map(|i| i.network.id).collect();
        let (Some(from), Some(to)) = (
            ids.iter().position(|&i| i == id),
            ids.iter().position(|&i| i == before),
        ) else {
            return ids;
        };
        let id = ids.remove(from);
        ids.insert(to, id);
        ids
    }

    pub fn by_key(&self, key: &[u8]) -> Option<&Item> {
        self.items.values().find(|i| i.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// The body of the last certificate in the chain, which names the network.
pub fn root(cert: &Certificate) -> Option<CertificateBody> {
    let mut cert = cert;
    while let Some(parent) = &cert.parent {
        cert = parent;
    }
    CertificateBody::decode(cert.body.as_slice()).ok()
}
