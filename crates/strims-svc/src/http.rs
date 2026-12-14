// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! HLS over HTTP: the running profile's HLS streams, answered from the
//! node factory's [`HlsRoutes`] for external players, and under
//! [`bootstrap::PREFIX`] the [bootstrap API](crate::bootstrap), on the
//! servers ([`server`](crate::server)) that serve them.
//!
//! The servers speak HTTP/1.1, and over TLS, HTTP/2 to the clients whose
//! handshake picks it (see [`http2`]).
//! Either way, `GET` and `HEAD` are answered from the routes, at the
//! node's clock; any other method answers 405, and a path (its query
//! included) over [`HlsSettings::max_path_bytes`] 414. Every response
//! carries a content type, a cache control, a content length,
//! `Access-Control-Allow-Origin: *` and `X-Content-Type-Options: nosniff`,
//! so a browser takes a body as its type says; a HEAD's has no body. The
//! bootstrap API's answers carry its content security policy
//! ([`bootstrap::POLICY`]) too.
//!
//! A streamed answer ([`Answer::stream`]) has no content length: its body
//! goes out as it comes, until it ends or the client goes. Each of its
//! chunks has [`RESPONSE_TIMEOUT`] to be sent, and nothing bounds the
//! whole. Over HTTP/1.1 it is close-delimited, the connection ending with
//! the body.
//!
//! A low-latency playlist's blocking reloads and hinted parts
//! ([`hls`](strims_video::hls#blocking)) wait for their stream within the
//! routes' bounds, for at most their timeout, after which they answer
//! 503. A request stops waiting when its client goes: an HTTP/1.1
//! connection's closing, or an HTTP/2 stream's reset. A waiting request
//! holds an entry in the servers' [`Fair`] table of held requests: one it
//! refuses answers 503 at once, and one it pushes out answers 503 then.
//!
//! HTTP/1.1 answers one request per connection:
//!
//! - From its accept, a connection has
//!   [`HlsSettings::request_head_timeout`] to finish its TLS handshake and
//!   send a request head of at most
//!   [`HlsSettings::max_request_head_bytes`]. It closes at the deadline,
//!   or when its handshake fails; a longer head answers 431, and one that
//!   doesn't parse 400.
//! - Every response carries `Connection: close`.
//! - A response has [`RESPONSE_TIMEOUT`] to be sent. The connection then
//!   ends its sending side (after TLS's `close_notify`) and takes what the
//!   client still sends, for at most [`LINGER`], before it closes: closing
//!   a socket with input unread resets the connection, which can drop the
//!   response before the client reads it.
//!
//! The connections themselves are bounded by the servers'
//! ([`server`](crate::server)).

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::time::Duration as StdDuration;

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::LocalBoxFuture;
use futures_util::stream::LocalBoxStream;
use http::{HeaderMap, HeaderName, HeaderValue};
use strims_rpc::Timer;
use strims_video::HlsSettings;
use strims_video::hls::{HlsAnswer, HlsResponse, HlsRoutes};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};

use crate::SvcTimer;
use crate::bootstrap;
use crate::fair::Fair;

/// How long a response may take to send.
const RESPONSE_TIMEOUT: StdDuration = StdDuration::from_secs(60);
/// How long an HTTP/2 connection stays open with no request in progress.
const IDLE_TIMEOUT: StdDuration = StdDuration::from_secs(30);
/// How long a connection that answered takes the client's input before it
/// closes.
const LINGER: StdDuration = StdDuration::from_secs(1);
/// The most header fields a request head holds.
const MAX_HEADERS: usize = 64;
/// The bytes a closing connection reads its client's input in.
const DRAIN_BUFFER: usize = 1024;

const ERROR_TYPE: &str = "text/plain; charset=utf-8";
const NO_STORE: &str = "no-store";

/// The server's bounds, from [`HlsSettings`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) max_path_bytes: usize,
    pub(crate) max_head_bytes: usize,
    pub(crate) head_timeout: StdDuration,
    /// [`RESPONSE_TIMEOUT`].
    pub(crate) response_timeout: StdDuration,
    /// [`IDLE_TIMEOUT`].
    pub(crate) idle_timeout: StdDuration,
}

impl Limits {
    pub(crate) fn new(s: &HlsSettings) -> Limits {
        Limits {
            max_path_bytes: s.max_path_bytes,
            max_head_bytes: s.max_request_head_bytes,
            head_timeout: s.request_head_timeout.to_std().unwrap_or_default(),
            response_timeout: RESPONSE_TIMEOUT,
            idle_timeout: IDLE_TIMEOUT,
        }
    }
}

/// What a server answers HTTP requests for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Routes {
    pub(crate) hls: bool,
    pub(crate) bootstrap: bool,
}

/// The HTTP routes' shared state, across the servers.
pub(crate) struct Http {
    routes: HlsRoutes,
    timer: SvcTimer,
    pub(crate) limits: Limits,
    /// The requests held open, shared with the bootstrap API's.
    held: Rc<Fair>,
    /// What answers under [`bootstrap::PREFIX`]; without it, those paths
    /// answer 503.
    bootstrap: Option<Rc<dyn ApiRoutes>>,
}

/// Routes the server answers beside HLS, under [`bootstrap::PREFIX`].
pub(crate) trait ApiRoutes {
    /// The answer to a `GET` of `path`, its query included, or a `HEAD`
    /// when `body` is false, from a client at `source`.
    fn request<'a>(
        &'a self,
        path: &'a str,
        body: bool,
        source: IpAddr,
    ) -> LocalBoxFuture<'a, Answer>;
}

/// A request head, or the answer to a head that isn't one.
#[derive(Debug)]
pub(crate) enum Head {
    Request {
        method: String,
        /// The path and its query.
        path: String,
        headers: HeaderMap,
        /// The bytes read past the head.
        rest: usize,
    },
    Error(Answer),
}

/// A body sent as it comes.
pub(crate) type BodyStream = LocalBoxStream<'static, Bytes>;

/// A response, and whether its body is sent.
pub(crate) struct Answer {
    pub(crate) response: HlsResponse,
    /// False for a HEAD.
    pub(crate) body: bool,
    /// The body, sent as it comes in place of the response's, which is
    /// then empty: the head carries no content length.
    pub(crate) stream: Option<BodyStream>,
    /// The `Content-Security-Policy` the head carries, if any.
    pub(crate) policy: Option<&'static str>,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("response", &self.response)
            .field("body", &self.body)
            .field("stream", &self.stream.is_some())
            .field("policy", &self.policy)
            .finish()
    }
}

impl Answer {
    /// `response`, its body sent unless `body` is false.
    pub(crate) fn whole(response: HlsResponse, body: bool) -> Answer {
        Answer {
            response,
            body,
            stream: None,
            policy: None,
        }
    }

    /// An error the server answers itself, with a body naming it.
    pub(crate) fn error(status: u16) -> Answer {
        let text: &[u8] = match status {
            400 => b"bad request\n",
            403 => b"forbidden\n",
            404 => b"not found\n",
            405 => b"method not allowed\n",
            414 => b"path too long\n",
            426 => b"upgrade required\n",
            431 => b"request head too large\n",
            500 => b"internal error\n",
            503 => b"service unavailable\n",
            _ => b"error\n",
        };
        Answer::whole(
            HlsResponse {
                status,
                content_type: ERROR_TYPE,
                cache_control: NO_STORE,
                body: Rc::from(text),
            },
            true,
        )
    }

    /// Whether the head carries a content length: not for a streamed
    /// body.
    pub(crate) fn has_length(&self) -> bool {
        self.stream.is_none()
    }

    /// The status line and headers.
    pub(crate) fn head(&self) -> String {
        self.head_with(self.has_length())
    }

    /// The status line and headers of a streamed body, which have no
    /// content length.
    fn head_streamed(&self) -> String {
        self.head_with(false)
    }

    fn head_with(&self, length: bool) -> String {
        let r = &self.response;
        let mut head = String::with_capacity(192);
        // Writing to a String can't fail.
        let _ = write!(
            head,
            "HTTP/1.1 {} {}\r\n\
             Content-Type: {}\r\n\
             Cache-Control: {}\r\n\
             Access-Control-Allow-Origin: *\r\n\
             X-Content-Type-Options: nosniff\r\n",
            r.status,
            reason(r.status),
            r.content_type,
            r.cache_control,
        );
        if let Some(policy) = self.policy {
            let _ = write!(head, "Content-Security-Policy: {policy}\r\n");
        }
        if length {
            let _ = write!(head, "Content-Length: {}\r\n", r.body.len());
        }
        if r.status == 405 {
            head.push_str("Allow: GET, HEAD\r\n");
        }
        if r.status == 426 {
            head.push_str("Sec-WebSocket-Version: 13\r\n");
        }
        head.push_str("Connection: close\r\n\r\n");
        head
    }
}

/// The reason phrase of a status the server answers.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        414 => "URI Too Long",
        426 => "Upgrade Required",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

impl Http {
    /// The routes of `routes` under `limits`, their waiting requests held
    /// in `held`.
    pub(crate) fn new(routes: HlsRoutes, timer: SvcTimer, limits: Limits, held: Rc<Fair>) -> Http {
        Http {
            routes,
            timer,
            limits,
            held,
            bootstrap: None,
        }
    }

    /// The server, answering the bootstrap API from `bootstrap`.
    pub(crate) fn with_bootstrap(self, bootstrap: Rc<dyn ApiRoutes>) -> Http {
        Http {
            bootstrap: Some(bootstrap),
            ..self
        }
    }

    /// The answer to a request of `method` and `path`, its query included,
    /// from a client at `source`, on a server answering `served`, once it
    /// has one: a request that blocks waits for its stream, up to its
    /// timeout, while it holds its entry among the held requests.
    pub(crate) async fn route(
        &self,
        method: &str,
        path: &str,
        source: IpAddr,
        served: Routes,
    ) -> Answer {
        let body = match method {
            "GET" => true,
            "HEAD" => false,
            _ => return Answer::error(405),
        };
        if path.len() > self.limits.max_path_bytes {
            return Answer::error(414);
        }
        let bootstrap = served.bootstrap && bootstrap::routes(path);
        if !bootstrap && !served.hls {
            return Answer::error(404);
        }
        if bootstrap {
            let answer = match &self.bootstrap {
                Some(b) => b.request(path, body, source).await,
                None => Answer {
                    body,
                    ..Answer::error(503)
                },
            };
            return Answer {
                policy: Some(bootstrap::POLICY),
                ..answer
            };
        }
        let response = match self.routes.request(self.timer.now(), path) {
            HlsAnswer::Ready(response) => response,
            HlsAnswer::Blocked(block) => {
                let Some((_held, evicted)) = self.held.admit(source, false) else {
                    return Answer::whole(HlsResponse::unavailable(), body);
                };
                let wait = block.timeout().to_std().unwrap_or_default();
                tokio::select! {
                    biased;
                    () = evicted => HlsResponse::unavailable(),
                    answer = timeout(wait, block) => {
                        answer.unwrap_or_else(|_| HlsResponse::unavailable())
                    }
                }
            }
        };
        Answer::whole(response, body)
    }

    /// Answers the request of `method` and `path` on `stream`, on a
    /// server answering `served`, and ends the connection. A client that
    /// closes the connection while its request waits gets no answer.
    pub(crate) async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut stream: S,
        method: &str,
        path: &str,
        addr: SocketAddr,
        served: Routes,
    ) {
        let mut answer = tokio::select! {
            biased;
            answer = self.route(method, path, addr.ip(), served) => {
                tracing::trace!(%addr, %path, status = answer.response.status, "HTTP request");
                answer
            }
            () = drain(&mut stream) => {
                tracing::debug!(%addr, "an HTTP client left while its request waited");
                return;
            }
        };
        if answer.body
            && let Some(body) = answer.stream.take()
        {
            self.stream(stream, &answer, body, addr).await;
            return;
        }
        reply_within(stream, &answer, addr, self.limits.response_timeout).await;
    }

    /// Sends `answer`'s head, then `body`, the stream taken from it, as it
    /// comes, close-delimited, and ends the connection: when the body
    /// ends, when a chunk can't be sent within the response timeout, or
    /// when the client goes.
    async fn stream<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        answer: &Answer,
        mut body: BodyStream,
        addr: SocketAddr,
    ) {
        let (mut rx, mut tx) = tokio::io::split(stream);
        let head = answer.head_streamed();
        let send = timeout(self.limits.response_timeout, tx.write_all(head.as_bytes()));
        if !matches!(send.await, Ok(Ok(()))) {
            tracing::debug!(%addr, "sending a streamed response's head failed");
            return;
        }
        loop {
            let chunk = tokio::select! {
                biased;
                chunk = body.next() => chunk,
                () = drain(&mut rx) => {
                    tracing::debug!(%addr, "a streamed response's client left");
                    return;
                }
            };
            let Some(chunk) = chunk else { break };
            let send = timeout(self.limits.response_timeout, async {
                tx.write_all(&chunk).await?;
                tx.flush().await
            });
            if !matches!(send.await, Ok(Ok(()))) {
                tracing::debug!(%addr, "sending a streamed response failed or timed out");
                return;
            }
        }
        let _ = timeout(self.limits.response_timeout, tx.shutdown()).await;
        let _ = timeout(LINGER, drain(&mut rx)).await;
    }
}

/// Reads a request head of at most `max` bytes by `deadline`; `None` when
/// the connection closes, fails or runs out of time first.
pub(crate) async fn read_head<S: AsyncRead + Unpin>(
    stream: &mut S,
    addr: SocketAddr,
    deadline: Instant,
    max: usize,
) -> Option<Head> {
    let mut head = vec![0u8; max];
    let mut len = 0;
    loop {
        let Some(free) = head.get_mut(len..).filter(|f| !f.is_empty()) else {
            return Some(Head::Error(Answer::error(431)));
        };
        let n = match timeout_at(deadline, stream.read(free)).await {
            Ok(Ok(0)) => return None,
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                tracing::debug!(%addr, error = %e, "reading a request failed");
                return None;
            }
            Err(_) => {
                tracing::debug!(%addr, "a request head timed out");
                return None;
            }
        };
        // `n` is at most `free.len()`, so `len` stays within `head`.
        len += n;
        if let Some(head) = parse_head(head.get(..len).unwrap_or_default()) {
            return Some(head);
        }
    }
}

/// The request the head `head` begins, or `None` while more bytes may
/// complete it.
pub(crate) fn parse_head(head: &[u8]) -> Option<Head> {
    let mut fields = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut req = httparse::Request::new(&mut fields);
    let len = match req.parse(head) {
        Ok(httparse::Status::Complete(len)) => len,
        Ok(httparse::Status::Partial) => return None,
        Err(httparse::Error::TooManyHeaders) => return Some(Head::Error(Answer::error(431))),
        Err(_) => return Some(Head::Error(Answer::error(400))),
    };
    let (Some(method), Some(path)) = (req.method, req.path) else {
        return Some(Head::Error(Answer::error(400)));
    };
    let mut headers = HeaderMap::with_capacity(req.headers.len());
    for h in req.headers.iter() {
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(h.name.as_bytes()),
            HeaderValue::from_bytes(h.value),
        ) else {
            return Some(Head::Error(Answer::error(400)));
        };
        headers.append(name, value);
    }
    Some(Head::Request {
        method: method.to_owned(),
        path: path.to_owned(),
        headers,
        rest: head.len().saturating_sub(len),
    })
}

/// Sends `answer` on `stream` within [`RESPONSE_TIMEOUT`], and closes the
/// connection.
pub(crate) async fn reply<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    answer: &Answer,
    addr: SocketAddr,
) {
    reply_within(stream, answer, addr, RESPONSE_TIMEOUT).await;
}

/// Sends `answer` within `within`, then takes what the client still sends
/// for at most [`LINGER`] and closes the connection.
async fn reply_within<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    answer: &Answer,
    addr: SocketAddr,
    within: StdDuration,
) {
    match timeout(within, respond(&mut stream, answer)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::debug!(%addr, error = %e, "sending a response failed");
            return;
        }
        Err(_) => {
            tracing::debug!(%addr, "sending a response timed out");
            return;
        }
    }
    let _ = timeout(LINGER, drain(&mut stream)).await;
}

/// Sends `answer` and ends the sending side.
async fn respond<S: AsyncWrite + Unpin>(stream: &mut S, answer: &Answer) -> std::io::Result<()> {
    stream.write_all(answer.head().as_bytes()).await?;
    if answer.body {
        stream.write_all(&answer.response.body).await?;
    }
    stream.shutdown().await
}

/// A route that streams what a test sends it.
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use bytes::Bytes;
    use futures_util::FutureExt;
    use std::net::IpAddr;

    use futures_util::future::LocalBoxFuture;
    use strims_video::hls::HlsResponse;
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::{Answer, ApiRoutes};

    /// Answers its first request with a streamed body of what `send`
    /// sends, ending when `send` drops; `dropped` is set once the server
    /// drops the body.
    pub(crate) struct Streaming {
        rx: RefCell<Option<tokio::sync::mpsc::UnboundedReceiver<Bytes>>>,
        pub(crate) dropped: Rc<Cell<bool>>,
    }

    struct Dropped(Rc<Cell<bool>>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    impl Streaming {
        pub(crate) fn new() -> (Rc<Streaming>, UnboundedSender<Bytes>) {
            let (tx, rx) = unbounded_channel();
            let s = Streaming {
                rx: RefCell::new(Some(rx)),
                dropped: Rc::new(Cell::new(false)),
            };
            (Rc::new(s), tx)
        }
    }

    impl ApiRoutes for Streaming {
        fn request<'a>(&'a self, _: &'a str, body: bool, _: IpAddr) -> LocalBoxFuture<'a, Answer> {
            let rx = self.rx.borrow_mut().take();
            let dropped = Dropped(self.dropped.clone());
            let body_stream = futures_util::stream::unfold((rx, dropped), |(mut rx, d)| async {
                let chunk = rx.as_mut()?.recv().await?;
                Some((chunk, (rx, d)))
            });
            let head = HlsResponse {
                status: 200,
                content_type: "application/octet-stream",
                cache_control: "no-store",
                body: Rc::from(&[][..]),
            };
            async move {
                Answer {
                    stream: Some(Box::pin(body_stream)),
                    ..Answer::whole(head, body)
                }
            }
            .boxed_local()
        }
    }
}

/// Reads and drops the client's input until it ends.
pub(crate) async fn drain<S: AsyncRead + Unpin>(stream: &mut S) {
    let mut buf = [0u8; DRAIN_BUFFER];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use futures_util::FutureExt;
    use rand_core::Rng;
    use strims_base::rng::det_rng;
    use strims_base::time::Duration;
    use strims_node::SystemClock;
    use strims_node::app::NodeTimer;
    use strims_video::hls::{HlsPart, HlsProfile, HlsStream, PlaylistConfig};
    use tokio::task::LocalSet;
    use tokio_rustls::TlsConnector;

    use tokio::net::TcpStream;
    use tokio::task::spawn_local;

    use std::net::Ipv4Addr;

    use super::*;
    use crate::TlsConfig;
    use crate::server::Server;
    use crate::server::testing::{serving as serving_http, serving_in};
    use crate::tls::Tls;
    use crate::tls::testing::{self, client, connect, dir, self_signed, write};

    /// Every route.
    const ALL: Routes = Routes {
        hls: true,
        bootstrap: true,
    };

    /// Routes holding one stream with one segment.
    struct Fixture {
        routes: HlsRoutes,
        _profile: HlsProfile,
        stream: HlsStream,
    }

    fn fixture() -> Fixture {
        let routes = HlsRoutes::new();
        let profile = routes.profile(&[1; 32]).unwrap();
        let now = NodeTimer(SystemClock).now();
        let stream = profile
            .open_stream(now, [2; 32], PlaylistConfig::default())
            .unwrap();
        stream.push_segment(b"init", b"media", Duration::from_millis(1500));
        Fixture {
            routes,
            _profile: profile,
            stream,
        }
    }

    fn limits() -> Limits {
        Limits::new(&HlsSettings::default())
    }

    /// The address requests come from in tests that don't connect.
    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    fn http(routes: &HlsRoutes, limits: Limits) -> Http {
        http_held(routes, limits, Fair::new(usize::MAX, usize::MAX))
    }

    /// [`http`], its waiting requests held in `held`.
    fn http_held(routes: &HlsRoutes, limits: Limits, held: Rc<Fair>) -> Http {
        Http::new(routes.clone(), NodeTimer(SystemClock), limits, held)
    }

    fn get(path: &str) -> Vec<u8> {
        format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").into_bytes()
    }

    /// The answer to the request head `head` begins, when it is whole and
    /// its request doesn't wait.
    fn answer(h: &Http, head: &[u8]) -> Option<Answer> {
        answer_on(h, head, ALL)
    }

    /// [`answer`] on a server answering `served`.
    fn answer_on(h: &Http, head: &[u8], served: Routes) -> Option<Answer> {
        match parse_head(head)? {
            Head::Error(answer) => Some(answer),
            Head::Request { method, path, .. } => {
                h.route(&method, &path, LOCAL, served).now_or_never()
            }
        }
    }

    #[test]
    fn gets_and_heads_answer_from_the_routes() {
        let f = fixture();
        let h = http(&f.routes, limits());
        let a = answer(&h, &get(f.stream.path())).unwrap();
        assert_eq!(a.response.status, 200);
        assert!(a.body);
        assert_eq!(a.response.content_type, "application/vnd.apple.mpegurl");
        let playlist = String::from_utf8(a.response.body.to_vec()).unwrap();
        assert!(playlist.contains("#EXTINF:1.500,"), "{playlist}");
        let head = a.head();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        for line in [
            "Content-Type: application/vnd.apple.mpegurl\r\n",
            "Cache-Control: no-cache\r\n",
            &format!("Content-Length: {}\r\n", playlist.len()),
            "Access-Control-Allow-Origin: *\r\n",
        ] {
            assert!(head.contains(line), "{head}");
        }
        assert!(head.ends_with("Connection: close\r\n\r\n"), "{head}");

        let req = format!("HEAD {} HTTP/1.0\r\n\r\n", f.stream.path());
        let a = answer(&h, req.as_bytes()).unwrap();
        assert_eq!(a.response.status, 200);
        assert!(!a.body);
        let other = f.stream.path().replace(&"02".repeat(32), &"03".repeat(32));
        for (path, status) in [("/nope", 404), (other.as_str(), 404), ("/hls/x", 400)] {
            let a = answer(&h, &get(path)).unwrap();
            assert_eq!(a.response.status, status, "{path}");
            assert!(a.head().contains("Access-Control-Allow-Origin: *\r\n"));
        }
    }

    #[test]
    fn requests_other_than_gets_and_heads_are_refused() {
        let f = fixture();
        let h = http(&f.routes, limits());
        let status = |req: &[u8]| answer(&h, req).map(|a| a.response.status);
        let post = format!("POST {} HTTP/1.1\r\n\r\n", f.stream.path());
        assert_eq!(status(post.as_bytes()), Some(405));
        assert!(Answer::error(405).head().contains("Allow: GET, HEAD\r\n"));
        assert_eq!(status(b"get / HTTP/1.1\r\n\r\n"), Some(405));
        let long = format!("/hls/{}", "a".repeat(256));
        assert_eq!(status(&get(&long)), Some(414));
        assert_eq!(status(b"GET /\0 HTTP/1.1\r\n\r\n"), Some(400));
        assert_eq!(status(b"\x16\x03\x01\x02\x00\x01\x00"), Some(400));
        let many = format!(
            "GET / HTTP/1.1\r\n{}\r\n",
            "A: b\r\n".repeat(MAX_HEADERS + 1)
        );
        assert_eq!(status(many.as_bytes()), Some(431));
        assert_eq!(status(b"GET /hls/ HTTP/1.1\r\nHost:"), None);
        assert_eq!(status(b""), None);
    }

    #[test]
    fn arbitrary_request_heads_never_panic() {
        let f = fixture();
        let h = http(&f.routes, limits());
        let mut rng = det_rng(5);
        let valid = get(f.stream.path());
        for i in 0..20_000 {
            let mut input = if i % 2 == 0 {
                valid.clone()
            } else {
                let mut b = vec![0u8; (rng.next_u32() % 600) as usize];
                rng.fill_bytes(&mut b);
                b
            };
            if !input.is_empty() {
                for _ in 0..1 + rng.next_u32() % 4 {
                    let at = (rng.next_u32() as usize) % input.len();
                    input[at] = rng.next_u32() as u8;
                }
                input.truncate((rng.next_u32() as usize) % (input.len() + 1));
            }
            let _ = answer(&h, &input);
        }
    }

    /// A server on localhost under `limits`.
    async fn serving(routes: &HlsRoutes, limits: Limits) -> (Rc<Server>, SocketAddr) {
        serving_http(Rc::new(http(routes, limits)), None).await
    }

    /// Sends `req` and reads until the server closes or resets the
    /// connection.
    async fn exchange(addr: SocketAddr, req: &[u8]) -> Vec<u8> {
        exchange_on(TcpStream::connect(addr).await.unwrap(), req).await
    }

    /// A connection to `addr` from 127.0.0.`last`, another source than
    /// another `last`'s.
    async fn connect_from(last: u8, addr: SocketAddr) -> TcpStream {
        let s = tokio::net::TcpSocket::new_v4().unwrap();
        s.bind(SocketAddr::from(([127, 0, 0, last], 0))).unwrap();
        s.connect(addr).await.unwrap()
    }

    /// [`exchange`] on `s`.
    async fn exchange_on(mut s: TcpStream, req: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if s.write_all(req).await.is_ok() {
            let read = timeout(StdDuration::from_secs(10), s.read_to_end(&mut out)).await;
            assert!(read.is_ok(), "the server didn't close the connection");
        }
        out
    }

    fn run(f: impl Future<Output = ()>) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(LocalSet::new().run_until(f));
    }

    #[test]
    fn a_connection_carries_one_answer() {
        run(async {
            let f = fixture();
            let (h, addr) = serving(&f.routes, limits()).await;
            let segment = f.stream.path().replace("index.m3u8", "");
            let playlist = String::from_utf8(
                f.routes
                    .get(NodeTimer(SystemClock).now(), f.stream.path())
                    .body
                    .to_vec(),
            )
            .unwrap();
            let seq = playlist.lines().find(|l| l.ends_with(".m4s")).unwrap();
            let out = exchange(addr, &get(&format!("{segment}{seq}"))).await;
            let text = String::from_utf8_lossy(&out);
            assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
            assert!(
                text.contains("Content-Type: video/iso.segment\r\n"),
                "{text}"
            );
            assert!(text.ends_with("\r\n\r\nmedia"), "{text}");

            // A pipelined request is read and dropped.
            let mut two = get(f.stream.path());
            two.extend_from_slice(&get(f.stream.path()));
            let out = exchange(addr, &two).await;
            let text = String::from_utf8_lossy(&out);
            assert_eq!(text.matches("HTTP/1.1").count(), 1, "{text}");
            assert!(text.ends_with(&playlist), "{text}");

            let head = format!("HEAD {} HTTP/1.1\r\n\r\n", f.stream.path());
            let out = exchange(addr, head.as_bytes()).await;
            let text = String::from_utf8_lossy(&out);
            assert!(
                text.contains(&format!("Content-Length: {}\r\n", playlist.len())),
                "{text}"
            );
            assert!(text.ends_with("Connection: close\r\n\r\n"), "{text}");
            assert!(h.connections() <= 1);
        });
    }

    /// Routes holding a low-latency stream of 1 s targets, so a blocked
    /// request times out after 3 s, and 100 ms parts, its first part
    /// pushed; the stream's path's directory and its first number.
    fn ll_fixture() -> (Fixture, String, u64) {
        let routes = HlsRoutes::new();
        let profile = routes.profile(&[1; 32]).unwrap();
        let now = NodeTimer(SystemClock).now();
        let config = PlaylistConfig {
            target: 1,
            part_target: Duration::from_millis(100),
            ..PlaylistConfig::default()
        };
        let stream = profile.open_stream(now, [2; 32], config).unwrap();
        stream.push_part(&part(0, b"p0"));
        let dir = stream.path().strip_suffix("index.m3u8").unwrap().to_owned();
        let first = u64::try_from(now.unix_millis()).unwrap();
        let f = Fixture {
            routes,
            _profile: profile,
            stream,
        };
        (f, dir, first)
    }

    /// Part `index` of the stream's first segment.
    fn part(index: u32, media: &[u8]) -> HlsPart {
        HlsPart {
            media: Rc::from(media),
            duration: Duration::from_millis(100),
            independent: index == 0,
            index,
            init: Rc::from(&b"init"[..]),
            discontinuity: false,
            published: NodeTimer(SystemClock).now(),
            vtt: None,
        }
    }

    #[test]
    fn a_blocking_reload_answers_once_its_part_comes() {
        run(async {
            let (f, dir, first) = ll_fixture();
            let (_h, addr) = serving(&f.routes, limits()).await;
            let reload = get(&format!("{dir}index.m3u8?_HLS_msn={first}&_HLS_part=1"));
            let hinted = get(&format!("{dir}part-{}.m4s", first + 1));
            let waits =
                [reload, hinted].map(|r| spawn_local(async move { exchange(addr, &r).await }));
            while f.routes.blocked(&[1; 32], &[2; 32]) < 2 {
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
            assert!(waits.iter().all(|w| !w.is_finished()));
            f.stream.push_part(&part(1, b"p1"));
            let [reload, hinted] = waits;
            let text = String::from_utf8(reload.await.unwrap()).unwrap();
            assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
            assert!(
                text.contains(&format!("URI=\"part-{}.m4s\"\n", first + 1)),
                "{text}"
            );
            let part = hinted.await.unwrap();
            assert!(
                part.ends_with(b"\r\n\r\np1"),
                "{}",
                String::from_utf8_lossy(&part)
            );
        });
    }

    #[test]
    fn a_blocked_request_answers_503_past_its_timeout() {
        run(async {
            let (f, dir, first) = ll_fixture();
            let (_h, addr) = serving(&f.routes, limits()).await;
            let started = Instant::now();
            let out = exchange(addr, &get(&format!("{dir}part-{}.m4s", first + 1))).await;
            let text = String::from_utf8_lossy(&out);
            assert!(
                text.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
                "{text}"
            );
            assert!(text.contains("Cache-Control: no-store\r\n"), "{text}");
            let waited = started.elapsed();
            assert!(waited >= StdDuration::from_millis(2900), "{waited:?}");
            assert_eq!(f.routes.blocked(&[1; 32], &[2; 32]), 0);
        });
    }

    #[test]
    fn a_client_that_leaves_ends_its_wait() {
        run(async {
            let (f, dir, first) = ll_fixture();
            let (h, addr) = serving(&f.routes, limits()).await;
            let mut s = TcpStream::connect(addr).await.unwrap();
            let reload = get(&format!("{dir}index.m3u8?_HLS_msn={first}&_HLS_part=1"));
            s.write_all(&reload).await.unwrap();
            while f.routes.blocked(&[1; 32], &[2; 32]) < 1 {
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
            drop(s);
            let started = Instant::now();
            while f.routes.blocked(&[1; 32], &[2; 32]) > 0 || !h.connections_empty() {
                assert!(started.elapsed() < StdDuration::from_secs(2));
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
        });
    }

    #[test]
    fn waiting_requests_are_shared_by_source() {
        run(async {
            let (f, dir, first) = ll_fixture();
            let held = Fair::new(3, 2);
            let h = Rc::new(http_held(&f.routes, limits(), held));
            let (_h, addr) = serving_http(h, None).await;
            let reload = get(&format!("{dir}index.m3u8?_HLS_msn={first}&_HLS_part=1"));
            let blocked = |n| {
                let routes = &f.routes;
                async move {
                    while routes.blocked(&[1; 32], &[2; 32]) != n {
                        tokio::time::sleep(StdDuration::from_millis(5)).await;
                    }
                }
            };
            let wait = |last| {
                let reload = reload.clone();
                async move {
                    let mut s = connect_from(last, addr).await;
                    s.write_all(&reload).await.unwrap();
                    s
                }
            };
            let mut a = vec![wait(2).await, wait(2).await];
            blocked(2).await;
            // A source at its bound: one more that would wait answers 503.
            let out = exchange_on(connect_from(2, addr).await, &reload).await;
            assert!(
                out.starts_with(b"HTTP/1.1 503 "),
                "{}",
                String::from_utf8_lossy(&out)
            );
            // A request that doesn't wait is answered.
            let playlist = get(&format!("{dir}index.m3u8"));
            let out = exchange_on(connect_from(2, addr).await, &playlist).await;
            assert!(out.starts_with(b"HTTP/1.1 200 OK\r\n"));
            let b = wait(3).await;
            blocked(3).await;
            // At the bound in all, another source's newcomer ends the
            // busiest source's newest wait.
            let c = wait(4).await;
            let mut newest = a.pop().unwrap();
            let mut out = Vec::new();
            newest.read_to_end(&mut out).await.unwrap();
            assert!(
                out.starts_with(b"HTTP/1.1 503 "),
                "{}",
                String::from_utf8_lossy(&out)
            );
            blocked(3).await;
            f.stream.push_part(&part(1, b"p1"));
            for mut s in a.into_iter().chain([b, c]) {
                let mut out = Vec::new();
                s.read_to_end(&mut out).await.unwrap();
                assert!(out.starts_with(b"HTTP/1.1 200 OK\r\n"));
            }
        });
    }

    #[test]
    fn slow_and_oversized_heads_are_cut_off() {
        run(async {
            let f = fixture();
            let limits = Limits {
                max_head_bytes: 64,
                head_timeout: StdDuration::from_millis(200),
                ..limits()
            };
            let (_h, addr) = serving(&f.routes, limits).await;
            let out = exchange(addr, b"GET / HTTP/1.1\r\nHost:").await;
            assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
            let big = format!("GET / HTTP/1.1\r\nA: {}\r\n\r\n", "b".repeat(64));
            let out = exchange(addr, big.as_bytes()).await;
            let text = String::from_utf8_lossy(&out);
            assert!(
                text.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
                "{text}"
            );
        });
    }

    /// The TLS of a certificate for localhost and 127.0.0.1, and a client
    /// that trusts it.
    fn tls(name: &str) -> (Rc<Tls>, TlsConnector) {
        let dir = dir(name);
        let (cert, key, root) = self_signed(&["localhost", "127.0.0.1"]);
        let (cert, key) = write(&dir, &cert, &key);
        let (tls, _) = Tls::load(&TlsConfig::new(cert, key)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (Rc::new(tls), client(&root, &[]))
    }

    /// A server on localhost under `limits`, over `tls`.
    async fn serving_tls(routes: &HlsRoutes, limits: Limits, tls: Rc<Tls>) -> SocketAddr {
        serving_http(Rc::new(http(routes, limits)), Some(tls))
            .await
            .1
    }

    #[test]
    fn tls_connections_carry_one_answer() {
        run(async {
            let f = fixture();
            let (tls, client) = tls("one-answer");
            let addr = serving_tls(&f.routes, limits(), tls).await;
            let mut s = connect(&client, addr, "127.0.0.1").await.unwrap();
            let playlist = format!("GET {} HTTP/1.1\r\nHost: x\r\n\r\n", f.stream.path());
            s.write_all(playlist.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            // The answer ends with TLS's close_notify: a truncated one
            // reads as an error.
            timeout(StdDuration::from_secs(10), s.read_to_end(&mut out))
                .await
                .unwrap()
                .unwrap();
            let text = String::from_utf8_lossy(&out);
            assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
            assert!(text.contains("#EXTINF:1.500,"), "{text}");
            assert!(text.contains("Connection: close\r\n"), "{text}");

            // A client that trusts another root refuses the handshake.
            let (_, _, other) = self_signed(&["localhost", "127.0.0.1"]);
            let refused = connect(&testing::client(&other, &[]), addr, "127.0.0.1").await;
            assert!(refused.is_err());
            assert!(connect(&client, addr, "localhost").await.is_ok());
        });
    }

    #[test]
    fn stalled_and_plaintext_tls_handshakes_are_cut_off() {
        run(async {
            let f = fixture();
            let (tls, _) = tls("cut-off");
            let limits = Limits {
                head_timeout: StdDuration::from_millis(200),
                ..limits()
            };
            let addr = serving_tls(&f.routes, limits, tls).await;
            let started = Instant::now();
            let out = exchange(addr, b"").await;
            assert!(out.is_empty());
            assert!(started.elapsed() < StdDuration::from_secs(5));
            let out = exchange(addr, &get(f.stream.path())).await;
            assert!(
                !String::from_utf8_lossy(&out).contains("HTTP/1.1"),
                "a plaintext request is answered: {out:?}"
            );
        });
    }

    #[test]
    fn bootstrap_paths_answer_503_without_the_api_and_404_where_it_isnt_served() {
        let f = fixture();
        let h = http(&f.routes, limits());
        let hls_only = Routes {
            hls: true,
            bootstrap: false,
        };
        let bootstrap_only = Routes {
            hls: false,
            bootstrap: true,
        };
        for path in ["/api/v1/directory/events", "/api/v1/invitation/x"] {
            let a = answer_on(&h, &get(path), hls_only).unwrap();
            assert_eq!(a.response.status, 404, "{path}");
            assert!(!a.head().contains("Content-Security-Policy"));
            let a = answer(&h, &get(path)).unwrap();
            assert_eq!(a.response.status, 503, "{path}");
            let head = a.head();
            assert!(
                head.contains("X-Content-Type-Options: nosniff\r\n"),
                "{head}"
            );
            assert!(
                head.contains("Content-Security-Policy: default-src 'none'; sandbox\r\n"),
                "{head}"
            );
        }
        let playlist = answer_on(&h, &get(f.stream.path()), bootstrap_only).unwrap();
        assert_eq!(playlist.response.status, 404);
        let a = answer(&h, &get("/api/v2/x")).unwrap();
        assert_eq!(a.response.status, 404);
        let head = a.head();
        assert!(
            head.contains("X-Content-Type-Options: nosniff\r\n"),
            "{head}"
        );
        assert!(!head.contains("Content-Security-Policy"), "{head}");
    }

    /// The bytes of `s` up to the end of a response head, and the head.
    async fn read_head(s: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(s.read(&mut byte).await.unwrap(), 1, "the head ended early");
            head.push(byte[0]);
        }
        String::from_utf8(head).unwrap()
    }

    #[test]
    fn a_streamed_answer_goes_out_as_it_comes_and_ends_the_connection_with_its_body() {
        run(async {
            let f = fixture();
            let (api, tx) = crate::http::testing::Streaming::new();
            let h = Rc::new(http(&f.routes, limits()).with_bootstrap(api.clone()));
            let (_server, addr) = serving_http(h, None).await;
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(&get("/api/v1/directory/events")).await.unwrap();
            let head = read_head(&mut s).await;
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
            assert!(!head.contains("Content-Length"), "{head}");
            assert!(
                head.contains("Access-Control-Allow-Origin: *\r\n"),
                "{head}"
            );
            assert!(
                head.contains("X-Content-Type-Options: nosniff\r\n"),
                "{head}"
            );
            assert!(
                head.contains("Content-Security-Policy: default-src 'none'; sandbox\r\n"),
                "{head}"
            );
            assert!(head.ends_with("Connection: close\r\n\r\n"), "{head}");
            for chunk in [&b"one"[..], b"two"] {
                tx.send(Bytes::from_static(chunk)).unwrap();
                let mut got = vec![0u8; chunk.len()];
                s.read_exact(&mut got).await.unwrap();
                assert_eq!(got, chunk);
            }
            drop(tx);
            let mut rest = Vec::new();
            timeout(StdDuration::from_secs(5), s.read_to_end(&mut rest))
                .await
                .unwrap()
                .unwrap();
            assert!(rest.is_empty());
            assert!(api.dropped.get());
        });
    }

    #[test]
    fn a_streamed_answer_stops_when_its_client_leaves() {
        run(async {
            let f = fixture();
            let (api, _tx) = crate::http::testing::Streaming::new();
            let h = Rc::new(http(&f.routes, limits()).with_bootstrap(api.clone()));
            let (h, addr) = serving_http(h, None).await;
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(&get("/api/v1/directory/events")).await.unwrap();
            read_head(&mut s).await;
            assert!(!api.dropped.get());
            drop(s);
            let left = timeout(StdDuration::from_secs(5), async {
                while !api.dropped.get() || !h.connections_empty() {
                    tokio::time::sleep(StdDuration::from_millis(5)).await;
                }
            });
            assert!(left.await.is_ok(), "the body outlived its client");
        });
    }

    #[test]
    fn a_source_at_its_bound_pushes_out_its_own_slow_connection() {
        run(async {
            let f = fixture();
            let h = Rc::new(http(&f.routes, limits()));
            let (h, addr) = serving_in(h, None, Fair::new(usize::MAX, 1)).await;
            let mut slow = TcpStream::connect(addr).await.unwrap();
            slow.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
            while h.connections() == 0 {
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
            let out = exchange(addr, &get(f.stream.path())).await;
            assert!(
                out.starts_with(b"HTTP/1.1 200 OK\r\n"),
                "{}",
                String::from_utf8_lossy(&out)
            );
            let mut rest = Vec::new();
            let closed = timeout(StdDuration::from_secs(5), slow.read_to_end(&mut rest)).await;
            assert!(closed.is_ok(), "the slow connection stayed open");
            assert!(rest.is_empty());
        });
    }
}
