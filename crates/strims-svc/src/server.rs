// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The service's HTTP servers: each listens on its address, over TLS with
//! its certificate if it has one, and serves the [`Service`]s its config
//! names.
//!
//! A connection has
//! [`HlsSettings::request_head_timeout`](strims_video::HlsSettings::request_head_timeout)
//! from its accept to finish its TLS handshake and send a request head of
//! at most
//! [`HlsSettings::max_request_head_bytes`](strims_video::HlsSettings::max_request_head_bytes).
//! At most
//! [`HlsSettings::max_connections`](strims_video::HlsSettings::max_connections)
//! of a server's connections are that far; the server closes the others
//! as they come. The head's path then picks the service, among those the
//! server serves: the API path the API, `/<hex profile key>` the running
//! node's links, the bootstrap API's prefix the bootstrap API, any other
//! path HLS; a path none of them takes answers 404. Over TLS, a server
//! serving HLS or the bootstrap API offers HTTP/2, which carries those
//! alone: WebSocket upgrades take HTTP/1.1.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration as StdDuration;

use data_encoding::HEXLOWER;
use http::HeaderMap;
use http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
use strims_node::{AcceptedWs, LinkIngress, TokioNet};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, spawn_local};
use tokio::time::{Instant, timeout_at};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;

use crate::Service;
use crate::api::{self, Api};
use crate::http::{Answer, Head, Http, Limits, Routes, read_head, reply};
use crate::http2;
use crate::tls::{self, Tls};

/// A short pause after a failed accept, so a listener error doesn't spin.
const ACCEPT_BACKOFF: StdDuration = StdDuration::from_millis(50);

/// A place among at most so many, given back when dropped.
pub(crate) struct Slot<'a>(&'a Cell<usize>);

impl<'a> Slot<'a> {
    /// A place in `count`, if it holds fewer than `max`.
    pub(crate) fn take(count: &'a Cell<usize>, max: usize) -> Option<Slot<'a>> {
        if count.get() >= max {
            return None;
        }
        count.set(count.get() + 1);
        Some(Slot(count))
    }

    /// The place in `count` its caller took.
    fn taken(count: &'a Cell<usize>) -> Slot<'a> {
        Slot(count)
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// What a server serves, each `Some` when it serves it.
pub(crate) struct Served {
    pub(crate) api: Option<Rc<Api>>,
    pub(crate) links: Option<LinkIngress<TokioNet>>,
    /// HLS and the bootstrap API, as `routes` says.
    pub(crate) http: Option<Rc<Http>>,
    pub(crate) routes: Routes,
}

/// A server's shared state.
pub(crate) struct Server {
    served: Served,
    tls: Option<Rc<Tls>>,
    head_timeout: StdDuration,
    max_head_bytes: usize,
    /// The most connections short of their routes.
    max_pending: usize,
    pending: Cell<usize>,
    /// Every connection being served.
    connections: RefCell<BTreeMap<u64, AbortHandle>>,
    next_id: Cell<u64>,
}

impl Server {
    /// A server of `served`, over `tls` if given, its connections bounded
    /// by `limits`.
    pub(crate) fn new(served: Served, tls: Option<Rc<Tls>>, limits: &Limits) -> Server {
        Server {
            served,
            tls,
            head_timeout: limits.head_timeout,
            max_head_bytes: limits.max_head_bytes,
            max_pending: limits.max_connections,
            pending: Cell::new(0),
            connections: RefCell::new(BTreeMap::new()),
            next_id: Cell::new(0),
        }
    }

    /// Stops serving every connection.
    pub(crate) fn close(&self) {
        let connections = std::mem::take(&mut *self.connections.borrow_mut());
        for c in connections.values() {
            c.abort();
        }
    }

    /// Whether no connection is being served.
    #[cfg(test)]
    pub(crate) fn connections_empty(&self) -> bool {
        self.connections.borrow().is_empty()
    }

    /// The connections being served.
    #[cfg(test)]
    pub(crate) fn connections(&self) -> usize {
        self.connections.borrow().len()
    }

    /// Serves `stream` from TLS's handshake on, if the server has TLS.
    async fn serve(&self, stream: TcpStream, addr: SocketAddr) {
        let pending = Slot::taken(&self.pending);
        if let Err(e) = stream.set_nodelay(true) {
            tracing::debug!(%addr, error = %e, "setting TCP_NODELAY failed");
        }
        let deadline = Instant::now() + self.head_timeout;
        let Some(tls) = &self.tls else {
            self.serve_http1(stream, addr, deadline, pending).await;
            return;
        };
        let acceptor = if self.served.http.is_some() {
            tls.h2()
        } else {
            tls.http1()
        };
        match timeout_at(deadline, acceptor.accept(stream)).await {
            Ok(Ok(stream)) if stream.get_ref().1.alpn_protocol() == Some(tls::H2) => {
                drop(pending);
                if let Some(http) = &self.served.http {
                    http2::serve(http, stream, addr, deadline, self.served.routes).await;
                }
            }
            Ok(Ok(stream)) => self.serve_http1(stream, addr, deadline, pending).await,
            Ok(Err(e)) => tracing::debug!(%addr, error = %e, "a TLS handshake failed"),
            Err(_) => tracing::debug!(%addr, "a TLS handshake timed out"),
        }
    }

    /// Reads `stream`'s request head by `deadline` and hands the
    /// connection to the service its path names.
    async fn serve_http1<S: Accepted>(
        &self,
        mut stream: S,
        addr: SocketAddr,
        deadline: Instant,
        pending: Slot<'_>,
    ) {
        let Some(head) = read_head(&mut stream, addr, deadline, self.max_head_bytes).await else {
            return;
        };
        drop(pending);
        let (method, path, headers, rest) = match head {
            Head::Error(answer) => {
                reply(stream, &answer, addr).await;
                return;
            }
            Head::Request {
                method,
                path,
                headers,
                rest,
            } => (method, path, headers, rest),
        };
        let upgrade = Upgrade {
            method: &method,
            headers: &headers,
            rest,
        };
        let route = path.split_once('?').map_or(path.as_str(), |(p, _)| p);
        let served = &self.served;
        if let Some(api) = served.api.as_ref().filter(|a| a.path() == route) {
            api::serve(api, stream, addr, upgrade, deadline).await;
        } else if let (Some(links), Some(key)) = (&served.links, link_key(route)) {
            link(links, stream, key, addr, upgrade, deadline).await;
        } else if let Some(http) = &served.http {
            http.exchange(stream, &method, &path, addr, served.routes)
                .await;
        } else {
            reply(stream, &Answer::error(404), addr).await;
        }
    }
}

/// A connection that may carry a link once its upgrade is answered.
pub(crate) trait Accepted: AsyncRead + AsyncWrite + Unpin {
    fn accepted(self) -> AcceptedWs<TokioNet>;
}

impl Accepted for TcpStream {
    fn accepted(self) -> AcceptedWs<TokioNet> {
        AcceptedWs::Plain(self)
    }
}

impl Accepted for tokio_rustls::server::TlsStream<TcpStream> {
    fn accepted(self) -> AcceptedWs<TokioNet> {
        AcceptedWs::Tls(Box::new(self))
    }
}

/// Removes a connection from its server's set when its task ends.
struct Connection {
    server: Rc<Server>,
    id: u64,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.server.connections.borrow_mut().remove(&self.id);
    }
}

/// Accepts `server`'s connections until aborted.
pub(crate) async fn accept(listener: TcpListener, server: Rc<Server>) {
    loop {
        match listener.accept().await {
            Ok((stream, addr)) => {
                if server.pending.get() >= server.max_pending {
                    tracing::debug!(%addr, "refusing a connection beyond the limit");
                    continue;
                }
                // Given back by the connection's task (`Slot::taken`).
                server.pending.set(server.pending.get() + 1);
                let id = server.next_id.get() + 1;
                server.next_id.set(id);
                let connection = Connection {
                    server: server.clone(),
                    id,
                };
                let task = spawn_local(async move {
                    let server = connection.server.clone();
                    server.serve(stream, addr).await;
                    drop(connection);
                });
                server
                    .connections
                    .borrow_mut()
                    .insert(id, task.abort_handle());
            }
            Err(e) => {
                tracing::debug!(error = %e, "accepting a connection failed");
                tokio::time::sleep(ACCEPT_BACKOFF).await;
            }
        }
    }
}

/// A request a WebSocket upgrade may answer.
#[derive(Clone, Copy)]
pub(crate) struct Upgrade<'a> {
    pub(crate) method: &'a str,
    pub(crate) headers: &'a HeaderMap,
    /// The bytes read past the head.
    pub(crate) rest: usize,
}

impl Upgrade<'_> {
    /// The head of the `101` answering the upgrade, with `extra` header
    /// fields, or the answer refusing it.
    fn answer(&self, extra: &[(&str, &str)]) -> Result<String, Answer> {
        let has_token = |name, token: &str| {
            self.headers
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .any(|t| t.trim().eq_ignore_ascii_case(token))
        };
        let version = self.headers.get(SEC_WEBSOCKET_VERSION);
        let key = self.headers.get(SEC_WEBSOCKET_KEY);
        // A client sends nothing more until the upgrade is answered.
        let (true, true, true, Some(key), 0) = (
            self.method == "GET",
            has_token(UPGRADE, "websocket") && has_token(CONNECTION, "upgrade"),
            version.is_some_and(|v| v == "13"),
            key,
            self.rest,
        ) else {
            return Err(Answer::error(400));
        };
        let mut head = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {}\r\n",
            derive_accept_key(key.as_bytes())
        );
        for (name, value) in extra {
            // Writing to a String can't fail.
            let _ = write!(head, "{name}: {value}\r\n");
        }
        head.push_str("\r\n");
        Ok(head)
    }
}

/// Answers `upgrade` on `stream` by `deadline`, its `101` carrying `extra`
/// header fields; whether the connection then carries WebSocket. A
/// refused upgrade is answered and closed.
pub(crate) async fn write_upgrade<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    addr: SocketAddr,
    upgrade: Upgrade<'_>,
    extra: &[(&str, &str)],
    deadline: Instant,
) -> bool {
    let head = match upgrade.answer(extra) {
        Ok(head) => head,
        Err(answer) => {
            reply(stream, &answer, addr).await;
            return false;
        }
    };
    let write = async {
        stream.write_all(head.as_bytes()).await?;
        stream.flush().await
    };
    match timeout_at(deadline, write).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            tracing::debug!(%addr, error = %e, "answering a WebSocket upgrade failed");
            false
        }
        Err(_) => {
            tracing::debug!(%addr, "answering a WebSocket upgrade timed out");
            false
        }
    }
}

/// The profile key a link's path, `/<hex profile key>`, names.
fn link_key(path: &str) -> Option<[u8; 32]> {
    let hex = path.strip_prefix('/')?;
    HEXLOWER.decode(hex.as_bytes()).ok()?.try_into().ok()
}

/// Answers a link's upgrade at `key` and hands the connection to the
/// running node of `key`; 404 when none runs.
async fn link<S: Accepted>(
    links: &LinkIngress<TokioNet>,
    mut stream: S,
    key: [u8; 32],
    addr: SocketAddr,
    upgrade: Upgrade<'_>,
    deadline: Instant,
) {
    if !links.routes(&key) {
        reply(stream, &Answer::error(404), addr).await;
        return;
    }
    if !write_upgrade(&mut stream, addr, upgrade, &[], deadline).await {
        return;
    }
    if !links.accept(&key, stream.accepted(), addr).await {
        tracing::debug!(%addr, "the node stopped before its link came");
    }
}

/// The routes of the services `services` names.
pub(crate) fn routes(services: &BTreeSet<Service>) -> Routes {
    Routes {
        hls: services.contains(&Service::Hls),
        bootstrap: services.contains(&Service::Bootstrap),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    #![allow(clippy::unwrap_used)]

    use std::net::SocketAddr;
    use std::rc::Rc;

    use tokio::net::TcpListener;
    use tokio::task::spawn_local;

    use super::{Served, Server, accept};
    use crate::http::{Http, Routes};
    use crate::tls::Tls;

    /// A server of `http`'s HLS and bootstrap routes on localhost, over
    /// `tls` if given.
    pub(crate) async fn serving(http: Rc<Http>, tls: Option<Rc<Tls>>) -> (Rc<Server>, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let limits = http.limits;
        let served = Served {
            api: None,
            links: None,
            http: Some(http),
            routes: Routes {
                hls: true,
                bootstrap: true,
            },
        };
        let server = Rc::new(Server::new(served, tls, &limits));
        spawn_local(accept(listener, server.clone()));
        (server, addr)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    fn upgrade_headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, HeaderValue::from_static("websocket"));
        h.insert(CONNECTION, HeaderValue::from_static("keep-alive, Upgrade"));
        h.insert(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13"));
        h.insert(
            SEC_WEBSOCKET_KEY,
            HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
        );
        h
    }

    #[test]
    fn upgrades_are_answered_by_rfc_6455() {
        let headers = upgrade_headers();
        let up = Upgrade {
            method: "GET",
            headers: &headers,
            rest: 0,
        };
        let head = up.answer(&[("Set-Cookie", "a=b")]).unwrap();
        assert!(head.starts_with("HTTP/1.1 101 Switching Protocols\r\n"));
        // RFC 6455's example key and its accept.
        assert!(head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
        assert!(head.ends_with("Set-Cookie: a=b\r\n\r\n"), "{head}");
    }

    #[test]
    fn requests_that_arent_upgrades_are_refused() {
        let refused = |method: &str, headers: &HeaderMap, rest: usize| {
            let up = Upgrade {
                method,
                headers,
                rest,
            };
            up.answer(&[]).err().map(|a| a.response.status)
        };
        let ok = upgrade_headers();
        assert_eq!(refused("GET", &ok, 0), None);
        assert_eq!(refused("POST", &ok, 0), Some(400));
        assert_eq!(refused("GET", &ok, 3), Some(400));
        for name in [
            UPGRADE,
            CONNECTION,
            SEC_WEBSOCKET_VERSION,
            SEC_WEBSOCKET_KEY,
        ] {
            let mut h = ok.clone();
            h.remove(&name);
            assert_eq!(refused("GET", &h, 0), Some(400), "{name}");
        }
        let mut old = ok.clone();
        old.insert(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("8"));
        assert_eq!(refused("GET", &old, 0), Some(400));
    }

    #[test]
    fn link_paths_name_a_key_in_lowercase_hex() {
        let hex = "ab".repeat(32);
        assert_eq!(link_key(&format!("/{hex}")), Some([0xab; 32]));
        for bad in [
            hex.clone(),
            format!("/{}", "AB".repeat(32)),
            format!("/{}", "ab".repeat(31)),
            format!("/{hex}/"),
            "/".to_owned(),
        ] {
            assert_eq!(link_key(&bad), None, "{bad}");
        }
    }
}
