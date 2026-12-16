// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! One viewer, as the watch page runs one: an anonymous profile's session
//! that joins the network with the relay's vended invitation and opens the
//! stream through its egress. Its node has no listeners and no WebRTC, so
//! its one link is the relay's.

use std::cell::RefCell;

use std::rc::Rc;
use std::time::Duration as StdDuration;

use data_encoding::BASE64URL_NOPAD;
use futures_util::{Sink, Stream, StreamExt};
use rustls::pki_types::ServerName;
use strims_base::rng::det_rng;
use strims_dao::auth;
use strims_kv::MemoryKv;
use strims_node::app::{AppConfig, NodeFactory, NodeTimer, PsiMode};
use strims_node::{Clock, SystemClock, TokioNet};
use strims_proto::network::v1::create_network_from_invitation_request::Invitation as InvitationField;
use strims_proto::network::v1::{CreateNetworkFromInvitationRequest, NetworkFrontendClient};
use strims_proto::video::v1::egress_open_stream_response::Body;
use strims_proto::video::v1::{EgressClient, EgressOpenStreamRequest};
use strims_rpc::{Client, Config as RpcConfig, Router, connect};
use strims_session::{Manager, SessionFactory};
use strims_video::units::record::{GOP_HEAD_LEN, Record, parse_record};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::spawn_local;
use tokio_rustls::TlsConnector;

use crate::ramp::Read;
use crate::relay::{pem_certs, tls_client};

/// The bytes of a record's start kept to read its header.
const HEAD_KEEP: usize = 128;
const _: () = assert!(HEAD_KEEP > GOP_HEAD_LEN);

/// How often a viewer reads its node's served bytes.
const SERVED_EVERY: StdDuration = StdDuration::from_secs(1);

/// How long a viewer tries for its invitation.
const INVITATION_WITHIN: StdDuration = StdDuration::from_secs(60);

/// How the viewers of a run join.
#[derive(Clone, Debug)]
pub struct ViewerConfig {
    /// The relay's bootstrap API origin: `https://host:port`.
    pub bootstrap: String,
    pub network_key: Vec<u8>,
    /// The run CA's certificates, in PEM, which the relay's chains to.
    pub ca_pem: Vec<u8>,
    /// Each stream's live window, a local option no peer sees.
    pub window_bytes: usize,
    /// Where the viewers' PSI sessions compute.
    pub psi: PsiMode,
    /// The run's start, in Unix ms on this host's clock.
    pub origin_ms: i64,
}

/// The stream a viewer watches: its listing's URI and MIME type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub swarm_uri: String,
    pub mime_type: String,
}

/// Where a viewer is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Joining,
    /// Its stream is open; it has read a unit once [`Progress::first_read_ms`]
    /// is set.
    Watching,
    /// It stopped on this failure.
    Failed(String),
}

/// What a viewer has done, shared with its shard.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    /// Unit records read since the shard last took them.
    pub reads: Vec<Read>,
    /// The stream's record bytes it has read, in all.
    pub read_bytes: u64,
    /// Its swarm's DATA and INTEGRITY bytes written to its peers.
    pub served_bytes: u64,
    /// When it joined the network, in ms from the run's start.
    pub joined_ms: Option<i64>,
    /// When it read its first unit, in ms from the run's start.
    pub first_read_ms: Option<i64>,
}

/// The time now in Unix ms.
fn now_ms() -> i64 {
    SystemClock.now().unix_millis()
}

/// Runs viewer `seed` watching `target` until its stream ends or fails,
/// noting what it does in `progress`.
pub async fn run(config: ViewerConfig, seed: u64, target: Target, progress: Rc<RefCell<Progress>>) {
    if let Err(e) = watch(&config, seed, &target, &progress).await {
        progress.borrow_mut().phase = Phase::Failed(e);
    }
}

async fn watch(
    config: &ViewerConfig,
    seed: u64,
    target: &Target,
    progress: &Rc<RefCell<Progress>>,
) -> Result<(), String> {
    let kv = MemoryKv::new();
    let seed = seed ^ (config.origin_ms as u64).rotate_left(32);
    let name = format!("viewer_{seed:016x}");
    let (key, _) = auth::sign_up(
        &kv,
        &name,
        "relayload",
        "relayload",
        &mut det_rng(seed),
        SystemClock.now(),
    )
    .await
    .map_err(|e| format!("signing the viewer up: {e}"))?;
    let mut app = AppConfig {
        tls_roots: pem_certs(&config.ca_pem)?,
        label: name,
        psi: config.psi,
        ..AppConfig::default()
    };
    app.transfer.discovery = false;
    app.video.egress.window_bytes = config.window_bytes;
    let factory = NodeFactory::new(TokioNet, SystemClock, app);
    let manager = Manager::new(
        kv,
        factory,
        NodeTimer(SystemClock),
        "relayload",
        det_rng(seed.wrapping_add(1)),
    );
    let (session, runtime) = manager
        .get_or_create(&key)
        .await
        .map_err(|e| format!("starting the viewer's session: {e:?}"))?;
    let router = Router::new();
    manager.factory().bind(&runtime, &session, &router);
    let (client, tasks) = frontend(router);
    let _tasks = Aborts(tasks);

    let invitation = invitation(config).await?;
    NetworkFrontendClient::new(client.clone())
        .create_network_from_invitation(&CreateNetworkFromInvitationRequest {
            alias: String::new(),
            invitation: Some(InvitationField::InvitationBytes(invitation)),
        })
        .await
        .map_err(|e| format!("joining the network: {e}"))?;
    progress.borrow_mut().joined_ms = Some(now_ms() - config.origin_ms);

    let mut stream = EgressClient::new(client.clone())
        .open_stream(&EgressOpenStreamRequest {
            swarm_uri: target.swarm_uri.clone(),
            network_keys: vec![config.network_key.clone()],
            mime_type: target.mime_type.clone(),
        })
        .await
        .map_err(|e| format!("opening the stream: {e}"))?;
    let mut head: Vec<u8> = Vec::with_capacity(HEAD_KEEP);
    let mut served = tokio::time::interval(SERVED_EVERY);
    served.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let node = runtime.node().clone();
    loop {
        tokio::select! {
            biased;
            // Once a second, so the stream never starves it.
            _ = served.tick() => {
                if let Ok(m) = node.meter_metrics().await {
                    let bytes = m.runner.swarms.iter().map(|s| s.upload_bytes).sum();
                    progress.borrow_mut().served_bytes = bytes;
                }
            }
            msg = stream.next() => {
                let msg = match msg {
                    None => return Err("the stream ended".into()),
                    Some(m) => m.map_err(|e| format!("the stream: {e}"))?,
                };
                match msg.body {
                    Some(Body::Open(_)) => progress.borrow_mut().phase = Phase::Watching,
                    Some(Body::Data(d)) => {
                        progress.borrow_mut().read_bytes += d.data.len() as u64;
                        if d.discontinuity {
                            head.clear();
                        }
                        let keep = HEAD_KEEP.saturating_sub(head.len()).min(d.data.len());
                        head.extend_from_slice(d.data.get(..keep).unwrap_or_default());
                        if d.segment_end {
                            note(&head, config.origin_ms, progress);
                            head.clear();
                        }
                    }
                    Some(Body::Error(e)) => return Err(format!("the stream failed: {}", e.message)),
                    None => {}
                }
            }
        }
    }
}

/// Notes the record whose first bytes are `head`, a unit's as a read.
fn note(head: &[u8], origin_ms: i64, progress: &RefCell<Progress>) {
    let Ok(Record::Unit { header, .. }) = parse_record(head) else {
        return;
    };
    let now = now_ms();
    let t_ms = now - origin_ms;
    let mut p = progress.borrow_mut();
    p.first_read_ms.get_or_insert(t_ms);
    p.reads.push(Read {
        t_ms,
        seq: (u64::from(header.track.0) << 40) | (header.seq & ((1 << 40) - 1)),
        lag_ms: now - header.published.unix_millis(),
    });
}

/// The relay's invitation to the network: its bootstrap API's answer,
/// tried until it answers 200.
async fn invitation(config: &ViewerConfig) -> Result<Vec<u8>, String> {
    let path = format!(
        "/api/v1/invitation/{}",
        BASE64URL_NOPAD.encode(&config.network_key)
    );
    let deadline = tokio::time::Instant::now() + INVITATION_WITHIN;
    loop {
        let last = match https_get(&config.bootstrap, &path, &config.ca_pem).await {
            Ok((200, body)) => return Ok(body),
            Ok((status, _)) => format!("the invitation answered {status}"),
            Err(e) => e,
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(last);
        }
        tokio::time::sleep(StdDuration::from_millis(500)).await;
    }
}

/// A GET of `path` at `origin` (`https://host:port`) over HTTP/1.1,
/// trusting the PEM certificates in `ca`: the answer's status and body.
pub async fn https_get(origin: &str, path: &str, ca: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let fail = |e: &dyn std::fmt::Display| format!("GET {origin}{path}: {e}");
    let authority = origin
        .strip_prefix("https://")
        .ok_or_else(|| fail(&"not an https:// origin"))?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => {
            (h, p.parse::<u16>().map_err(|e| fail(&e))?)
        }
        _ => (authority, 443),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| fail(&e))?;
    let name = ServerName::try_from(host.to_owned()).map_err(|e| fail(&e))?;
    let mut tls = TlsConnector::from(tls_client(Some(ca))?)
        .connect(name, tcp)
        .await
        .map_err(|e| fail(&e))?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    tls.write_all(req.as_bytes()).await.map_err(|e| fail(&e))?;
    let mut reply = Vec::new();
    // The server closes the connection after its answer, which TLS may end
    // without a close_notify.
    let _ = tls.read_to_end(&mut reply).await;
    let at = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| fail(&"no head in the answer"))?;
    let head = String::from_utf8_lossy(reply.get(..at).unwrap_or_default()).into_owned();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail(&"no status in the answer"))?;
    Ok((status, reply.get(at + 4..).unwrap_or_default().to_vec()))
}

/// Aborts its tasks when dropped.
struct Aborts([tokio::task::AbortHandle; 2]);

impl Drop for Aborts {
    fn drop(&mut self) {
        for t in &self.0 {
            t.abort();
        }
    }
}

#[derive(Debug)]
struct Closed;

fn reader(rx: mpsc::UnboundedReceiver<Vec<u8>>) -> impl Stream<Item = Result<Vec<u8>, Closed>> {
    Box::pin(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|m| (Ok(m), rx))
    }))
}

fn writer(tx: mpsc::UnboundedSender<Vec<u8>>) -> impl Sink<Vec<u8>, Error = Closed> {
    Box::pin(futures_util::sink::unfold(
        tx,
        |tx, m: Vec<u8>| async move {
            tx.send(m).map_err(|_| Closed)?;
            Ok(tx)
        },
    ))
}

/// A client of `router`'s methods over an in-process connection, and the
/// connection's two tasks.
fn frontend(router: Router) -> (Client, [tokio::task::AbortHandle; 2]) {
    let (to_server, from_client) = mpsc::unbounded_channel();
    let (to_client, from_server) = mpsc::unbounded_channel();
    let (client, conn) = connect(
        RpcConfig::frontend(),
        reader(from_server),
        writer(to_server),
        None,
    );
    let (_, server) = connect(
        RpcConfig::frontend(),
        reader(from_client),
        writer(to_client),
        Some(router),
    );
    let tasks = [
        spawn_local(async move {
            let _ = conn.await;
        })
        .abort_handle(),
        spawn_local(async move {
            let _ = server.await;
        })
        .abort_handle(),
    ];
    (client, tasks)
}
