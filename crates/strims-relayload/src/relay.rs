// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The relay under test, driven over its API as fleetd drives a relay
//! (infra/pkg/fleet/worlds/live/svc.go): paired to the home's profile,
//! assigned swarms by autoseed rules, and read by its metrics.

use std::future::ready;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use futures_util::{SinkExt, Stream, StreamExt};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use strims_proto::auth::v1::sign_in_request::{Credentials, Password};
use strims_proto::auth::v1::{AuthFrontendClient, PairingToken, SignInRequest};
use strims_proto::autoseed::v1::{
    AutoseedFrontendClient, Config as AutoseedConfig, CreateRuleRequest, GetConfigRequest,
    ListRulesRequest, Rule, SetConfigRequest,
};
use strims_proto::metrics::v1::{Metrics, MetricsFrontendClient, WatchMetricsRequest};
use strims_rpc::{Client, Config as RpcConfig, connect};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::task::spawn_local;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};

/// The label of the rules [`Relay::assign`] creates: fleetd's.
pub const RULE_LABEL: &str = "fleetd";

/// The relay's metrics fields [`Relay::watch`] reads.
pub const WATCH_FIELDS: [&str; 13] = [
    "time",
    "memory.live_bytes",
    "node.driver.bytes_written",
    "node.host.links_active",
    "node.links.transmit_pending",
    "node.runner.peers.host_id",
    "node.runner.peers.queues.dropped",
    "node.runner.swarms.id",
    "node.runner.swarms.upload_bytes",
    "node.runner.swarms.channels",
    "node.runner.swarms.readers",
    "node.runner.swarms.push.sheds_sent",
    "node.runner.swarms.push.stale_drops",
];

/// How a relay process runs: its store, device name, servers and the
/// bounds the ramp raises.
#[derive(Clone, Debug)]
pub struct RelayArgs {
    pub db: PathBuf,
    pub device: String,
    /// Where its API listens: a private or loopback address.
    pub api: SocketAddr,
    /// Where its links, HLS and bootstrap API listen, over TLS.
    pub public: SocketAddr,
    pub cert: PathBuf,
    pub key: PathBuf,
    /// The address its link URIs and the invitations' bootstrap URL name.
    pub public_ip: IpAddr,
    /// The port its link URIs and the invitations' bootstrap URL name.
    pub public_port: u16,
    pub max_connections: usize,
    pub max_connections_per_source: usize,
}

impl RelayArgs {
    /// The `wss://` URL viewers' invitations dial, less the profile key.
    pub fn bootstrap_ws_url(&self) -> String {
        format!(
            "wss://{}",
            SocketAddr::new(self.public_ip, self.public_port)
        )
    }

    /// strims-svc's arguments, as infra/fleet/image/relay.sh gives them.
    pub fn argv(&self) -> Vec<String> {
        vec![
            "--db".into(),
            self.db.display().to_string(),
            "--device".into(),
            self.device.clone(),
            "--server".into(),
            format!("control={}", self.api),
            "--serve".into(),
            "api=control".into(),
            "--server".into(),
            format!(
                "public={},cert={},key={}",
                self.public,
                self.cert.display(),
                self.key.display()
            ),
            "--serve".into(),
            "links,hls,bootstrap=public".into(),
            "--public-ip".into(),
            self.public_ip.to_string(),
            "--ws-public-port".into(),
            self.public_port.to_string(),
            "--bootstrap-ws-url".into(),
            self.bootstrap_ws_url(),
            "--max-connections".into(),
            self.max_connections.to_string(),
            "--max-connections-per-source".into(),
            self.max_connections_per_source.to_string(),
        ]
    }
}

/// One relay swarm's counters in a [`RelaySample`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SwarmSample {
    pub id: Vec<u8>,
    /// DATA and INTEGRITY bytes written to its peers since it was added.
    pub upload_bytes: u64,
    /// Its channels: one per peer in the swarm, the source's and each
    /// viewer's.
    pub channels: u64,
    /// Its readers on the relay itself.
    pub readers: u64,
    /// Subscribers it closed because its uplink saturated.
    pub sheds_sent: u64,
    /// Pushes it dropped for waiting past ppspp's `PUSH_STALE`.
    pub stale_drops: u64,
}

/// The relay's counters at one snapshot of its metrics. Counters are
/// totals since the node started, summed over its links or peers where
/// named; the rates are the reader's to take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelaySample {
    /// The snapshot's time on the relay's clock, in Unix ns.
    pub time_ns: i64,
    /// Bytes its driver handed its links (fleetd's egress reading).
    pub written_bytes: u64,
    pub links: u64,
    /// Bytes queued on its links, summed.
    pub transmit_pending_bytes: u64,
    /// Data each peer's queues dropped, by the peer's host id.
    pub queue_dropped: Vec<(Vec<u8>, u64)>,
    /// The heap's live bytes; `None` where the relay counts none.
    pub memory_bytes: Option<u64>,
    pub swarms: Vec<SwarmSample>,
}

impl RelaySample {
    /// A sample of a snapshot of [`WATCH_FIELDS`].
    pub fn of(m: &Metrics) -> RelaySample {
        let node = m.node.as_ref();
        let runner = node.and_then(|n| n.runner.as_ref());
        RelaySample {
            time_ns: m.time,
            written_bytes: node
                .and_then(|n| n.driver.as_ref())
                .map_or(0, |d| d.bytes_written),
            links: node
                .and_then(|n| n.host.as_ref())
                .map_or(0, |h| h.links_active),
            transmit_pending_bytes: node
                .map_or(0, |n| n.links.iter().map(|l| l.transmit_pending).sum()),
            queue_dropped: runner.map_or_else(Vec::new, |r| {
                r.peers
                    .iter()
                    .filter_map(|p| Some((p.host_id.clone(), p.queues.as_ref()?.dropped)))
                    .collect()
            }),
            memory_bytes: m.memory.as_ref().map(|mm| mm.live_bytes),
            swarms: runner.map_or_else(Vec::new, |r| {
                r.swarms
                    .iter()
                    .map(|s| SwarmSample {
                        id: s.id.clone(),
                        upload_bytes: s.upload_bytes,
                        channels: s.channels,
                        readers: s.readers,
                        sheds_sent: s.push.as_ref().map_or(0, |p| p.sheds_sent),
                        stale_drops: s.push.as_ref().map_or(0, |p| p.stale_drops),
                    })
                    .collect()
            }),
        }
    }
}

/// The relay's API, signed in as the fleet signs in.
pub struct Relay {
    client: Client,
}

impl Relay {
    /// Connects to the relay's API at `url` (`ws://` or `wss://`, a
    /// `wss://` certificate verified against the public roots and the PEM
    /// certificates in `ca`).
    pub async fn connect(url: &str, ca: Option<&[u8]>) -> Result<Relay, String> {
        Ok(Relay {
            client: api(url, ca).await?,
        })
    }

    /// The API's client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Signs the relay in to `profile` with the home's pairing `token`,
    /// as fleetd's Unlock pairs a relay whose store lacks the profile.
    pub async fn pair(
        &self,
        profile: &str,
        password: &str,
        token: PairingToken,
    ) -> Result<(), String> {
        AuthFrontendClient::new(self.client.clone())
            .sign_in(&SignInRequest {
                credentials: Some(Credentials::Password(Password {
                    name: profile.into(),
                    password: password.into(),
                    pairing_token: Some(token),
                    ..Default::default()
                })),
                ..Default::default()
            })
            .await
            .map(drop)
            .map_err(|e| format!("pairing the relay: {e}"))
    }

    /// Has the relay seed `swarms` of the network `key`, as fleetd's
    /// Assign does: a rule labelled [`RULE_LABEL`] for each swarm it has
    /// no rule of, then autoseed enabled.
    pub async fn assign(&self, key: &[u8], swarms: &[Vec<u8>]) -> Result<(), String> {
        let autoseed = AutoseedFrontendClient::new(self.client.clone());
        let rules = autoseed
            .list_rules(&ListRulesRequest {})
            .await
            .map_err(|e| format!("listing the relay's rules: {e}"))?
            .rules;
        let fleet_rule =
            |r: &Rule, id: &[u8]| r.network_key == key && r.salt.is_empty() && r.swarm_id == id;
        for id in swarms {
            if rules.iter().any(|r| fleet_rule(r, id)) {
                continue;
            }
            autoseed
                .create_rule(&CreateRuleRequest {
                    rule: Some(Rule {
                        network_key: key.to_vec(),
                        swarm_id: id.clone(),
                        label: RULE_LABEL.into(),
                        ..Default::default()
                    }),
                })
                .await
                .map_err(|e| format!("creating a rule: {e}"))?;
        }
        let enabled = autoseed
            .get_config(&GetConfigRequest {})
            .await
            .map_err(|e| format!("autoseed's config: {e}"))?
            .config
            .is_some_and(|c| c.enable);
        if !enabled {
            autoseed
                .set_config(&SetConfigRequest {
                    config: Some(AutoseedConfig { enable: true }),
                })
                .await
                .map_err(|e| format!("enabling autoseed: {e}"))?;
        }
        Ok(())
    }

    /// The relay's [`WATCH_FIELDS`] every `interval_ms`, a snapshot at
    /// once and one every interval after.
    pub async fn watch(
        &self,
        interval_ms: i32,
    ) -> Result<impl Stream<Item = Result<RelaySample, String>> + use<>, String> {
        let stream = MetricsFrontendClient::new(self.client.clone())
            .watch_metrics(&WatchMetricsRequest {
                interval_ms,
                fields: WATCH_FIELDS.iter().map(|&f| f.to_owned()).collect(),
            })
            .await
            .map_err(|e| format!("watching the relay's metrics: {e}"))?;
        Ok(stream.map(|r| {
            r.map_err(|e| format!("the relay's metrics: {e}"))
                .and_then(|m| {
                    m.metrics
                        .as_ref()
                        .map(RelaySample::of)
                        .ok_or_else(|| "a snapshot without metrics".to_owned())
                })
        }))
    }
}

/// A frontend RPC client over a WebSocket connection to the API at `url`,
/// as strims-svc's command line connects.
pub async fn api(url: &str, ca: Option<&[u8]>) -> Result<Client, String> {
    let fail = |e: &dyn std::fmt::Display| format!("connecting to {url}: {e}");
    let req = url.into_client_request().map_err(|e| fail(&e))?;
    let uri = req.uri().clone();
    let secure = match uri.scheme_str() {
        Some("ws") => false,
        Some("wss") => true,
        _ => return Err(format!("an API is a ws:// or wss:// URL: {url}")),
    };
    let host = uri
        .host()
        .ok_or_else(|| fail(&"no host"))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| fail(&e))?;
    let config = Some(ws_config());
    if secure {
        let name = ServerName::try_from(host).map_err(|e| fail(&e))?;
        let tls = TlsConnector::from(tls_client(ca)?)
            .connect(name, tcp)
            .await
            .map_err(|e| fail(&e))?;
        let (ws, _) = tokio_tungstenite::client_async_with_config(req, tls, config)
            .await
            .map_err(|e| fail(&e))?;
        Ok(rpc_client(ws))
    } else {
        let (ws, _) = tokio_tungstenite::client_async_with_config(req, tcp, config)
            .await
            .map_err(|e| fail(&e))?;
        Ok(rpc_client(ws))
    }
}

/// The certificates of the PEM text `pem`.
pub fn pem_certs(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, String> {
    CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("a PEM certificate: {e}"))
}

/// A TLS client trusting the PEM certificates in `ca`, or the public roots
/// without them.
pub fn tls_client(ca: Option<&[u8]>) -> Result<Arc<ClientConfig>, String> {
    let mut roots = RootCertStore::empty();
    match ca {
        Some(pem) => {
            for cert in pem_certs(pem)? {
                roots
                    .add(cert)
                    .map_err(|e| format!("a CA certificate: {e}"))?;
            }
        }
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The API's frames: one RPC message each, as the API takes them.
fn ws_config() -> WebSocketConfig {
    let max = RpcConfig::frontend().max_message_bytes + strims_rpc::wire::MAX_VARINT_LEN;
    WebSocketConfig::default()
        .max_message_size(Some(max))
        .max_frame_size(Some(max))
}

/// An RPC client over `ws`, its connection driven on a local task.
fn rpc_client<S>(ws: WebSocketStream<S>) -> Client
where
    S: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let (sink, stream) = ws.split();
    let reader = stream.filter_map(|m| {
        ready(match m {
            Ok(Message::Binary(b)) => Some(Ok(b)),
            Ok(_) => None,
            Err(e) => Some(Err(e)),
        })
    });
    let writer =
        sink.with(|b: Vec<u8>| ready(Ok::<_, tungstenite::Error>(Message::Binary(b.into()))));
    let (client, conn) = connect(
        RpcConfig::frontend(),
        Box::pin(reader),
        Box::pin(writer),
        None,
    );
    spawn_local(async move {
        let _ = conn.await;
    });
    client
}
