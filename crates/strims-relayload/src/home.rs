// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The source: a strims-svc whose profile owns the network (its CA), with
//! an RTMP ingress channel per profile stream, which synthetic publishers
//! stream to. It pairs the relay and links to it as fleetd's home does
//! (infra/pkg/fleet/worlds/live/svc.go's pairingToken).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration as StdDuration;

use data_encoding::HEXLOWER;
use strims_base::rng::det_rng;
use strims_crypto::CertificateChain;
use strims_ppspp::Uri;
use strims_proto::auth::v1::{AuthFrontendClient, PairingToken, SignUpRequest};
use strims_proto::network::v1::CreateServerRequest;
use strims_proto::network::v1::NetworkFrontendClient;
use strims_proto::network::v1::bootstrap::{
    BootstrapClientWebSocketOptions, BootstrapFrontendClient, CreateBootstrapClientRequest,
    create_bootstrap_client_request,
};
use strims_proto::network::v1::directory::listing::Content;
use strims_proto::network::v1::directory::{
    DirectoryFrontendClient, FrontendGetListingsRequest, ListingContentType, ListingSnippet,
};
use strims_proto::replication::v1::{CreatePairingTokenRequest, ReplicationFrontendClient};
use strims_proto::video::v1::{
    VideoChannelCreateRequest, VideoChannelFrontendClient, VideoIngressClient, VideoIngressConfig,
    VideoIngressGetChannelUrlRequest, VideoIngressSetConfigRequest,
};
use strims_rpc::Client;
use strims_video::amf0::Value;
use strims_video::synth::publisher::{Publisher, PublisherConfig};
use strims_video::synth::script::{MetaValue, Script, ScriptConfig, Tag, TagKind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

use crate::profile::{MAX_STREAMS, Profile};

/// How long a publisher's script runs before it loops.
pub const SCRIPT_SECS: u32 = 60;

/// The audio a stream of at least [`AUDIO_FROM_BPS`] carries, in bits per
/// second; the rest of its bitrate is video.
pub const AUDIO_BPS: u64 = 128_000;
/// The least bitrate a stream carries audio at.
pub const AUDIO_FROM_BPS: u64 = 512_000;

/// How a home process runs: its store, and its API, which alone it serves.
#[derive(Clone, Debug)]
pub struct HomeArgs {
    pub db: PathBuf,
    pub api: SocketAddr,
}

impl HomeArgs {
    /// strims-svc's arguments.
    pub fn argv(&self) -> Vec<String> {
        vec![
            "--db".into(),
            self.db.display().to_string(),
            "--device".into(),
            "home".into(),
            "--server".into(),
            format!("api={}", self.api),
            "--serve".into(),
            "api=api".into(),
            "--ingress-sessions".into(),
            MAX_STREAMS.to_string(),
        ]
    }
}

/// A profile stream's ingress channel at the home.
#[derive(Clone, Debug)]
pub struct Channel {
    pub id: u64,
    /// Its swarm's id: the channel's key.
    pub swarm_id: Vec<u8>,
    /// Where its publisher connects, and its stream key there.
    pub ingress_addr: String,
    pub stream_key: String,
}

/// A stream's media listing in the network's directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The profile stream it lists.
    pub stream: usize,
    pub swarm_id: Vec<u8>,
    pub swarm_uri: String,
    pub mime_type: String,
}

/// The home's API, signed in to the profile it signed up.
pub struct Home {
    client: Client,
    profile_key: Vec<u8>,
    pub network_id: u64,
    pub network_key: Vec<u8>,
    /// The profile's streams' channels, in profile order.
    pub channels: Vec<Channel>,
}

impl Home {
    /// Signs `name` up on the home whose API `client` is connected to,
    /// creates its network (named `name`, as fleetd names the fleet's) and
    /// a channel per stream of `profile`, and turns its RTMP ingress on at
    /// `ingress`.
    pub async fn set_up(
        client: Client,
        name: &str,
        password: &str,
        profile: &Profile,
        ingress: SocketAddr,
    ) -> Result<Home, String> {
        let signed_up = AuthFrontendClient::new(client.clone())
            .sign_up(&SignUpRequest {
                name: name.into(),
                password: password.into(),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("signing the home's profile up: {e}"))?;
        let profile_key = signed_up
            .profile
            .and_then(|p| p.key)
            .map(|k| k.public)
            .ok_or("a profile without a key")?;
        let network = NetworkFrontendClient::new(client.clone())
            .create_server(&CreateServerRequest {
                name: name.into(),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("creating the network: {e}"))?
            .network
            .ok_or("no network created")?;
        let cert = network
            .certificate
            .as_ref()
            .ok_or("a network without a certificate")?;
        let network_key = CertificateChain::decode(cert)
            .map_err(|e| format!("the network's certificate: {e}"))?
            .network_key()
            .to_vec();
        let channels_api = VideoChannelFrontendClient::new(client.clone());
        let mut created = Vec::new();
        for (i, s) in profile.streams.iter().enumerate() {
            let title = s.name.clone().unwrap_or_else(|| format!("stream {i}"));
            let channel = channels_api
                .create(&VideoChannelCreateRequest {
                    directory_listing_snippet: Some(ListingSnippet {
                        title,
                        channel_name: format!("relayload {i}"),
                        ..Default::default()
                    }),
                    network_key: network_key.clone(),
                })
                .await
                .map_err(|e| format!("creating channel {i}: {e}"))?
                .channel
                .ok_or("no channel created")?;
            let key = channel
                .key
                .map(|k| k.public)
                .ok_or("a channel without a key")?;
            created.push((channel.id, key));
        }
        let ingress_api = VideoIngressClient::new(client.clone());
        ingress_api
            .set_config(&VideoIngressSetConfigRequest {
                config: Some(VideoIngressConfig {
                    enabled: true,
                    server_addr: ingress.to_string(),
                    ..Default::default()
                }),
            })
            .await
            .map_err(|e| format!("turning the ingress on: {e}"))?;
        let mut channels = Vec::new();
        for (id, swarm_id) in created {
            let url = ingress_api
                .get_channel_url(&VideoIngressGetChannelUrlRequest { id })
                .await
                .map_err(|e| format!("channel {id}'s URL: {e}"))?;
            channels.push(Channel {
                id,
                swarm_id,
                ingress_addr: url.server_addr,
                stream_key: url.stream_key,
            });
        }
        Ok(Home {
            client,
            profile_key,
            network_id: network.id,
            network_key,
            channels,
        })
    }

    /// The API's client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// A token that pairs a relay as a device of the profile.
    pub async fn pairing_token(&self) -> Result<PairingToken, String> {
        ReplicationFrontendClient::new(self.client.clone())
            .create_pairing_token(&CreatePairingTokenRequest {
                network_id: self.network_id,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("pairing: {e}"))?
            .token
            .ok_or_else(|| "pairing: no token".to_owned())
    }

    /// Has the home dial the relay's links at `ws_url` (its `wss://` origin)
    /// under the profile's key, as fleetd's home dials the relay zone. The
    /// relay's certificate is the run's own, which the home doesn't check.
    pub async fn link_relay(&self, ws_url: &str) -> Result<(), String> {
        let url = format!(
            "{}/{}",
            ws_url.trim_end_matches('/'),
            HEXLOWER.encode(&self.profile_key)
        );
        BootstrapFrontendClient::new(self.client.clone())
            .create_client(&CreateBootstrapClientRequest {
                client_options: Some(
                    create_bootstrap_client_request::ClientOptions::WebsocketOptions(
                        BootstrapClientWebSocketOptions {
                            url,
                            insecure_skip_verify_tls: true,
                        },
                    ),
                ),
            })
            .await
            .map(drop)
            .map_err(|e| format!("linking the relay: {e}"))
    }

    /// The network's media listings of the profile's streams, as fleetd's
    /// listedSwarms reads them, in stream order.
    pub async fn listed(&self) -> Result<Vec<Listed>, String> {
        let res = DirectoryFrontendClient::new(self.client.clone())
            .get_listings(&FrontendGetListingsRequest {
                content_types: vec![ListingContentType::Media as i32],
                network_keys: vec![self.network_key.clone()],
            })
            .await
            .map_err(|e| format!("listings: {e}"))?;
        let mut out = Vec::new();
        for nl in res.listings {
            if nl.network.as_ref().map(|n| n.key.as_slice()) != Some(&self.network_key) {
                continue;
            }
            for item in nl.listings {
                let Some(Content::Media(media)) = item.listing.and_then(|l| l.content) else {
                    continue;
                };
                let Ok(uri) = Uri::parse(&media.swarm_uri) else {
                    continue;
                };
                let id = uri.id.as_bytes().to_vec();
                if let Some(stream) = self.channels.iter().position(|c| c.swarm_id == id) {
                    out.push(Listed {
                        stream,
                        swarm_id: id,
                        swarm_uri: media.swarm_uri,
                        mime_type: media.mime_type,
                    });
                }
            }
        }
        out.sort_by_key(|l| l.stream);
        out.dedup_by_key(|l| l.stream);
        Ok(out)
    }
}

/// The script a stream of `bitrate_bps` loops: [`SCRIPT_SECS`] of 30 fps
/// video in 2 s GOPs, with [`AUDIO_BPS`] of it audio from
/// [`AUDIO_FROM_BPS`] up.
pub fn script(bitrate_bps: u64) -> Script {
    let audio = bitrate_bps >= AUDIO_FROM_BPS;
    let audio_bps = if audio { AUDIO_BPS } else { 0 };
    let video = bitrate_bps.saturating_sub(audio_bps).max(1);
    Script::new(&ScriptConfig {
        video_bitrate: u32::try_from(video).unwrap_or(u32::MAX),
        audio,
        audio_bitrate: u32::try_from(audio_bps).unwrap_or(0),
        duration_secs: SCRIPT_SECS,
        ..ScriptConfig::default()
    })
}

/// Whether `tag` is a header a looped script sends only once: its
/// metadata or a codec's sequence header.
fn header(tag: &Tag) -> bool {
    match tag.kind {
        TagKind::Metadata => true,
        TagKind::Video | TagKind::Audio => tag.body.get(1) == Some(&0),
    }
}

/// A publisher's RTMP connection to an ingress.
pub struct Publish {
    stream: TcpStream,
    publisher: Publisher,
    input: Vec<u8>,
    output: Vec<u8>,
    closed: bool,
}

impl Publish {
    /// Connects to `addr` and publishes `live/<key>`, within `limit`.
    pub async fn open(addr: &str, key: &str, limit: StdDuration) -> Result<Publish, String> {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|e| format!("connecting to the ingress at {addr}: {e}"))?;
        let mut p = Publish {
            stream,
            publisher: Publisher::new(PublisherConfig::new("live", key), &mut det_rng(0x70)),
            input: vec![0; 64 * 1024],
            output: vec![0; 64 * 1024],
            closed: false,
        };
        let end = Instant::now() + limit;
        while !p.publisher.publish_accepted() && !p.closed && Instant::now() < end {
            if let Some((code, why)) = p.publisher.refused() {
                return Err(format!("the ingress refused the publish: {code}: {why}"));
            }
            p.exchange(Instant::now() + StdDuration::from_millis(10))
                .await?;
        }
        if p.publisher.publish_accepted() {
            Ok(p)
        } else {
            Err("the ingress didn't accept the publish".into())
        }
    }

    async fn flush(&mut self) {
        loop {
            let n = self.publisher.poll_transmit(&mut self.output);
            if n == 0 || self.closed {
                return;
            }
            let out = self.output.get(..n).unwrap_or_default();
            if self.stream.write_all(out).await.is_err() {
                self.closed = true;
            }
        }
    }

    /// Takes and answers the server's bytes until `deadline`.
    async fn exchange(&mut self, deadline: Instant) -> Result<(), String> {
        while !self.closed {
            self.flush().await;
            let read = tokio::select! {
                biased;
                r = self.stream.read(&mut self.input) => Some(r),
                () = tokio::time::sleep_until(deadline) => None,
            };
            match read {
                None => return Ok(()),
                Some(Ok(0) | Err(_)) => self.closed = true,
                Some(Ok(n)) => self
                    .publisher
                    .handle_input(self.input.get(..n).unwrap_or_default())
                    .map_err(|e| format!("the ingress's RTMP: {e:?}"))?,
            }
        }
        Ok(())
    }

    fn send(&mut self, tag: &Tag, at: u32, metadata: &[(String, MetaValue)]) -> Result<(), String> {
        let sent = match tag.kind {
            TagKind::Video => self.publisher.send_video(at, &tag.body),
            TagKind::Audio => self.publisher.send_audio(at, &tag.body),
            TagKind::Metadata => {
                let fields: Vec<(&str, Value<'_>)> = metadata
                    .iter()
                    .map(|(k, v)| {
                        let v = match v {
                            MetaValue::Number(n) => Value::Number(*n),
                            MetaValue::Bool(b) => Value::Boolean(*b),
                            MetaValue::String(s) => Value::String(s),
                        };
                        (k.as_str(), v)
                    })
                    .collect();
                self.publisher.send_metadata(&fields)
            }
        };
        sent.map_err(|e| format!("sending a tag: {e:?}"))
    }

    /// Sends `script`'s tags at their times, looping it without its
    /// headers, until the ingress closes the connection.
    pub async fn stream(mut self, script: &Script) -> Result<(), String> {
        let start = Instant::now();
        let loop_ms = SCRIPT_SECS.saturating_mul(1000);
        for round in 0u32.. {
            let base = round.saturating_mul(loop_ms);
            for tag in &script.tags {
                if round > 0 && header(tag) {
                    continue;
                }
                let at = base.saturating_add(tag.timestamp);
                self.exchange(start + StdDuration::from_millis(u64::from(at)))
                    .await?;
                if self.closed {
                    return Err("the ingress closed the publishing connection".into());
                }
                self.send(tag, at, &script.metadata)?;
            }
        }
        Ok(())
    }
}

/// Publishes a looped [`script`] of `bitrate_bps` to `channel` until the
/// ingress closes the connection; retries the publish within `limit`.
pub async fn publish(
    channel: &Channel,
    bitrate_bps: u64,
    limit: StdDuration,
) -> Result<(), String> {
    let script = script(bitrate_bps);
    let end = Instant::now() + limit;
    let publish = loop {
        match Publish::open(&channel.ingress_addr, &channel.stream_key, limit).await {
            Ok(p) => break p,
            Err(e) if Instant::now() >= end => return Err(e),
            Err(_) => tokio::time::sleep(StdDuration::from_millis(250)).await,
        }
    };
    publish.stream(&script).await
}
