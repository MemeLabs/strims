// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The UI's connections: WebSocket upgrades at the API path of the server
//! that serves the API, each served as a frontend RPC connection with its
//! own router. A connection buffers a frontend message of up to 10 MiB, so
//! the API holds at most [`MAX_CONNECTIONS`] in a [`Fair`] table of its
//! own, beside its server's: one it refuses answers 503, and one it pushes
//! out ends.

use std::future::ready;
use std::io;
use std::net::SocketAddr;
use std::rc::Rc;

use data_encoding::BASE64URL;
use futures_util::future::LocalBoxFuture;
use futures_util::{Sink, SinkExt, Stream, StreamExt, sink, stream};
use http::HeaderMap;
use http::header::COOKIE;
use strims_dao::seal::StorageKey;
use strims_proto::auth::v1::register_auth_frontend_service;
use strims_rpc::{Client, Config as RpcConfig, Connection, Router, connect, wire::MAX_VARINT_LEN};
use strims_session::AuthService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task::spawn_local;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message};

use crate::SvcManager;
use crate::fair::Fair;
use crate::http::{Answer, reply};
use crate::server::{Upgrade, write_upgrade};

const SESSION_COOKIE: &str = "session_key";
/// How long the browser keeps the session cookie: 30 days.
const SESSION_COOKIE_MAX_AGE: u32 = 30 * 24 * 60 * 60;

/// Why a connection's transport failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WsError {
    #[error(transparent)]
    Ws(#[from] tungstenite::Error),
    /// The UI sends only binary messages.
    #[error("unexpected text message")]
    Text,
}

/// The most UI connections served at once.
pub(crate) const MAX_CONNECTIONS: usize = 64;

/// The messages each way of an in-process connection holds unread.
const LOCAL_BACKLOG: usize = 64;

/// A frontend connection to `manager`'s profiles within the process, both
/// ends driven on local tasks. It ends once its clients are dropped.
pub(crate) fn connect_local(manager: Rc<SvcManager>, session_key: [u8; 32]) -> Client {
    let (to_service, from_ui) = mpsc::channel(LOCAL_BACKLOG);
    let (to_ui, from_service) = mpsc::channel(LOCAL_BACKLOG);

    let service = frontend(
        manager,
        Some(StorageKey::from_bytes(session_key)),
        Box::pin(messages(from_ui)),
        Box::pin(sender(to_ui)),
    );
    let (client, ui) = connect(
        RpcConfig::frontend(),
        Box::pin(messages(from_service)),
        Box::pin(sender(to_service)),
        None,
    );
    for conn in [
        Box::pin(async move { service.await.is_ok() }) as LocalBoxFuture<'static, bool>,
        Box::pin(async move { ui.await.is_ok() }),
    ] {
        spawn_local(conn);
    }
    client
}

fn messages(rx: mpsc::Receiver<Vec<u8>>) -> impl Stream<Item = Result<Vec<u8>, io::Error>> {
    stream::unfold(rx, |mut rx| async move {
        let message = rx.recv().await?;
        Some((Ok(message), rx))
    })
}

fn sender(tx: mpsc::Sender<Vec<u8>>) -> impl Sink<Vec<u8>, Error = io::Error> {
    sink::unfold(tx, |tx, message: Vec<u8>| async move {
        tx.send(message)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(tx)
    })
}

/// The API's shared state.
pub(crate) struct Api {
    manager: Rc<SvcManager>,
    path: String,
    /// The connections being served. Bound: [`MAX_CONNECTIONS`].
    connections: Rc<Fair>,
}

impl Api {
    /// The API of `manager`'s profiles at `path`, at most `per_source` of
    /// its connections from one source.
    pub(crate) fn new(manager: Rc<SvcManager>, path: String, per_source: usize) -> Api {
        Api {
            manager,
            path,
            connections: Fair::new(MAX_CONNECTIONS, per_source),
        }
    }

    /// The path the API upgrades connections at.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

/// The WebSocket limits of the UI's connections: a message holds one
/// frontend RPC message and its length.
fn ws_config() -> WebSocketConfig {
    let max = RpcConfig::frontend().max_message_bytes + MAX_VARINT_LEN;
    WebSocketConfig::default()
        .max_message_size(Some(max))
        .max_frame_size(Some(max))
}

/// The session key in the request's `session_key` cookie, if it holds 32
/// bytes in padded URL-safe base64.
fn cookie_key(headers: &HeaderMap) -> Option<[u8; 32]> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .filter(|(name, _)| *name == SESSION_COOKIE)
        .find_map(|(_, value)| BASE64URL.decode(value.as_bytes()).ok()?.try_into().ok())
}

/// The `Set-Cookie` value that keeps `key` in the browser.
fn session_cookie(key: &[u8; 32]) -> String {
    format!(
        "{SESSION_COOKIE}={}; Max-Age={SESSION_COOKIE_MAX_AGE}; HttpOnly; Secure; SameSite=None",
        BASE64URL.encode(key)
    )
}

/// A frontend RPC connection of `manager`'s profiles, with a router of its
/// own. A persisted sign-in's token is sealed with `session_key`; without
/// one the UI gets the profile key itself to keep.
pub(crate) fn frontend<R, W, B, E>(
    manager: Rc<SvcManager>,
    session_key: Option<StorageKey>,
    reader: R,
    writer: W,
) -> Connection<R, W>
where
    R: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    W: Sink<Vec<u8>, Error = E> + Unpin,
{
    let mut router = Router::new();
    let auth = AuthService::new(manager, session_key, router.clone());
    register_auth_frontend_service(&mut router, Rc::new(auth));
    let (_, conn) = connect(RpcConfig::frontend(), reader, writer, Some(router));
    conn
}

/// Answers `upgrade` on `stream` by `deadline` and serves the frontend on
/// the connection until it ends, or its place among the API's connections
/// goes; 503 when the API's table refuses it.
pub(crate) async fn serve<S>(
    api: &Api,
    mut stream: S,
    addr: SocketAddr,
    upgrade: Upgrade<'_>,
    deadline: Instant,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some((_place, evicted)) = api.connections.admit(addr.ip(), false) else {
        reply(stream, &Answer::error(503), addr).await;
        return;
    };
    let session_key = match cookie_key(upgrade.headers) {
        Some(key) => key,
        None => {
            let mut key = [0u8; 32];
            if getrandom::fill(&mut key).is_err() {
                reply(stream, &Answer::error(500), addr).await;
                return;
            }
            key
        }
    };
    let cookie = session_cookie(&session_key);
    let extra = [("Set-Cookie", cookie.as_str())];
    if !write_upgrade(&mut stream, addr, upgrade, &extra, deadline).await {
        return;
    }
    let ws = WebSocketStream::from_raw_socket(stream, Role::Server, Some(ws_config())).await;

    let (sink, stream) = ws.split();
    let reader = stream
        .take_while(|m| ready(!matches!(m, Ok(Message::Close(_)))))
        .filter_map(|m| {
            ready(match m {
                Ok(Message::Binary(b)) => Some(Ok(b)),
                Ok(Message::Text(_)) => Some(Err(WsError::Text)),
                Ok(_) => None,
                Err(e) => Some(Err(WsError::Ws(e))),
            })
        });
    let writer = sink
        .sink_map_err(WsError::Ws)
        .with(|b: Vec<u8>| ready(Ok::<_, WsError>(Message::Binary(b.into()))));

    tracing::debug!(%addr, "frontend connected");
    let conn = frontend(
        api.manager.clone(),
        Some(StorageKey::from_bytes(session_key)),
        Box::pin(reader),
        Box::pin(writer),
    );
    tokio::select! {
        biased;
        () = evicted => tracing::debug!(%addr, "a UI connection was closed to make room"),
        res = conn => tracing::debug!(%addr, ?res, "frontend disconnected"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    #[test]
    fn session_cookies_round_trip() {
        let key = [7u8; 32];
        let set = session_cookie(&key);
        assert!(set.contains("Max-Age=2592000; HttpOnly; Secure; SameSite=None"));
        let value = set.split(';').next().unwrap();
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_str("a=b; c").unwrap());
        headers.append(
            COOKIE,
            HeaderValue::from_str(&format!("x=1; {value}")).unwrap(),
        );
        assert_eq!(cookie_key(&headers), Some(key));
    }

    #[test]
    fn malformed_session_cookies_are_ignored() {
        for v in [
            "session_key=",
            "session_key=AAAA",
            "session_key=not base64!",
            &format!("session_key={}", BASE64URL.encode(&[1u8; 31])),
            &format!("other={}", BASE64URL.encode(&[1u8; 32])),
        ] {
            let mut headers = HeaderMap::new();
            headers.append(COOKIE, HeaderValue::from_str(v).unwrap());
            assert_eq!(cookie_key(&headers), None, "{v}");
        }
    }
}
