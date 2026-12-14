// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! WebSocket links a server outside the node accepted
//! ([`WsListen::Served`](crate::app::WsListen::Served)): the server answers
//! the upgrade at `/<hex profile key>` and hands the connection to the
//! running node whose key it names.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
#[allow(clippy::disallowed_types)]
// the node task, which tokio::spawn sends, holds its registration
use std::sync::Mutex;

use strims_node_core::Leftover;
use strims_vnic::LinkConfig;
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::link::{Input, Transport, ws_config};
use crate::net::Net;
use crate::transport::{IoConfig, send_queue};

/// Where a node's links are served from: the server's address and whether
/// it takes them over TLS, and the ingress it hands them to.
pub(crate) struct Served<N: Net> {
    pub(crate) ingress: LinkIngress<N>,
    pub(crate) addr: SocketAddr,
    pub(crate) secure: bool,
}

/// A connection whose WebSocket upgrade its server answered.
pub enum AcceptedWs<N: Net> {
    Plain(N::TcpStream),
    Tls(Box<tokio_rustls::server::TlsStream<N::TcpStream>>),
}

/// The running nodes that take served links, by profile key. Clones share
/// them.
pub struct LinkIngress<N: Net> {
    #[allow(clippy::disallowed_types)] // never held across an await
    nodes: Arc<Mutex<Nodes<N>>>,
}

struct Nodes<N: Net> {
    by_key: BTreeMap<[u8; 32], Entry<N>>,
    /// The next registration's id.
    next: u64,
}

impl<N: Net> Clone for LinkIngress<N> {
    fn clone(&self) -> Self {
        LinkIngress {
            nodes: self.nodes.clone(),
        }
    }
}

impl<N: Net> Default for LinkIngress<N> {
    fn default() -> Self {
        #[allow(clippy::disallowed_types)] // as the field's
        let nodes = Mutex::new(Nodes {
            by_key: BTreeMap::new(),
            next: 0,
        });
        LinkIngress {
            nodes: Arc::new(nodes),
        }
    }
}

struct Entry<N: Net> {
    /// Tells this node's registration from a later one of the same key.
    id: u64,
    net: N,
    io: IoConfig,
    input: mpsc::Sender<Input<N>>,
}

impl<N: Net> LinkIngress<N> {
    /// Whether a running node takes links at `key`.
    pub fn routes(&self, key: &[u8; 32]) -> bool {
        self.lock().by_key.contains_key(key)
    }

    /// Hands the node of `key` a link from `addr`; false when none runs.
    pub async fn accept(&self, key: &[u8; 32], stream: AcceptedWs<N>, addr: SocketAddr) -> bool {
        let Some((net, io, input)) = self
            .lock()
            .by_key
            .get(key)
            .map(|e| (e.net.clone(), e.io.clone(), e.input.clone()))
        else {
            return false;
        };
        let socket = match &stream {
            AcceptedWs::Plain(s) => s,
            AcceptedWs::Tls(s) => s.get_ref().0,
        };
        // WebSocket links carry vnic's small writes too: TCP_NODELAY.
        if let Err(e) = net.configure_tcp(socket, &io.tcp) {
            tracing::debug!(error = %e, "ws socket options");
        }
        let notsent_lowat = send_queue(&net, socket, &io);
        let config = Some(ws_config());
        let transport = match stream {
            AcceptedWs::Plain(s) => Transport::Ws(Box::new(
                WebSocketStream::from_raw_socket(s, Role::Server, config).await,
            )),
            AcceptedWs::Tls(s) => Transport::Wss(Box::new(
                WebSocketStream::from_raw_socket(
                    tokio_rustls::TlsStream::Server(*s),
                    Role::Server,
                    config,
                )
                .await,
            )),
        };
        let msg = Input::Connected {
            dial: None,
            transport,
            config: LinkConfig::ws().with_remote(Some(addr)),
            leftover: Leftover::default(),
            notsent_lowat,
            rtc: None,
            in_process: false,
        };
        input.send(msg).await.is_ok()
    }

    /// Routes `io.profile_key`'s links to `input` until the guard drops.
    pub(crate) fn register(
        &self,
        net: N,
        io: IoConfig,
        input: mpsc::Sender<Input<N>>,
    ) -> Registration<N> {
        let key = io.profile_key;
        let mut nodes = self.lock();
        let id = nodes.next;
        nodes.next += 1;
        nodes.by_key.insert(key, Entry { id, net, io, input });
        Registration {
            ingress: self.clone(),
            key,
            id,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Nodes<N>> {
        // An entry is whole after any panic, so a poisoned map still holds.
        self.nodes.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A node's place in a [`LinkIngress`], removed when dropped.
pub(crate) struct Registration<N: Net> {
    ingress: LinkIngress<N>,
    key: [u8; 32],
    id: u64,
}

impl<N: Net> Drop for Registration<N> {
    fn drop(&mut self) {
        let mut nodes = self.ingress.lock();
        if nodes.by_key.get(&self.key).is_some_and(|e| e.id == self.id) {
            nodes.by_key.remove(&self.key);
        }
    }
}
