// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A relay of a fleet profile: a service started with no profile, which a
//! controller signs in over its API, with a pairing token from the
//! profile's home service the first time and by password after a restart.
//!
//! The home service signs the profile up and creates its network, so it
//! holds the network's CA; its bootstrap client links the relay's node to
//! it. Until a profile runs on the relay, its bootstrap API answers 503.
//! Once the paired profile runs, the API serves every network the profile
//! owns: it vends the network's invitations, which dial the relay with the
//! profile's key, and its event stream names the network; a network the
//! relay doesn't hold answers 503, as the profile may yet own it. The
//! relay's device record carries its name, at home too once replication
//! brings it, and keeps it after a restart that names no device. Home then
//! deletes the relay's device.
//!
//! Each step prints how long it took.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration as StdDuration;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use prost::Message as _;
use strims_crypto::CertificateChain;
use strims_proto::auth::v1::sign_in_request::{Credentials, Password};
use strims_proto::auth::v1::{AuthFrontendClient, PairingToken, SignInRequest, SignUpRequest};
use strims_proto::network::v1::bootstrap::bootstrap_client::ClientOptions;
use strims_proto::network::v1::bootstrap::{
    BootstrapClientWebSocketOptions, BootstrapFrontendClient, CreateBootstrapClientRequest,
    create_bootstrap_client_request,
};
use strims_proto::network::v1::directory::FrontendWatchListingsResponse;
use strims_proto::network::v1::directory::frontend_watch_listings_response::event::Event as WatchEvent;
use strims_proto::network::v1::{
    CreateServerRequest, Invitation, InvitationV0, NetworkFrontendClient,
};
use strims_proto::profile::v1::{
    DeleteDeviceRequest, Device, ListDevicesRequest, ProfileFrontendClient,
};
use strims_proto::replication::v1::{CreatePairingTokenRequest, ReplicationFrontendClient};
use strims_rpc::Client;
use strims_svc::{BootstrapConfig, Config, Db, ServerConfig, Service, Svc, SvcError};
use support::tls::dir;
use support::video::{STEP, Steps, request};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

const NAME: &str = "fleet";
const PASSWORD: &str = "pw";
const DEVICE: &str = "r1";
const WS_URL: &str = "wss://relay.example";

/// The most a record takes to reach another linked device of the profile.
const REPLICATION: StdDuration = StdDuration::from_secs(120);

/// A relay on the store `db`: no profile, named [`DEVICE`], its API on a
/// server of its own, and its links, HLS and the bootstrap API, for every
/// network its profile owns, on another.
fn relay_config(db: &Path) -> Config {
    Config {
        servers: vec![
            ServerConfig::new("127.0.0.1:0", [Service::Api]),
            ServerConfig::new(
                "127.0.0.1:0",
                [Service::Links, Service::Hls, Service::Bootstrap],
            ),
        ],
        db: Db::File(db.to_owned()),
        device: Some(DEVICE.into()),
        bootstrap: Some(BootstrapConfig {
            networks: Vec::new(),
            ws_url: WS_URL.into(),
        }),
        ..local_config()
    }
}

/// Starts a service of `config` once its store opens. A stopped service's
/// store closes as the executor drops the tasks the stop aborted, and the
/// tasks of its node's links go a scheduling round after the node's.
async fn restart(config: Config) -> Svc {
    for _ in 0..100 {
        match Svc::start(config.clone()).await {
            Ok(svc) => return svc,
            Err(SvcError::Store(_)) => tokio::task::yield_now().await,
            Err(e) => panic!("{e}"),
        }
    }
    panic!("the stopped service's store stays open");
}

async fn sign_in(client: &Client, name: &str, pairing_token: Option<PairingToken>) -> u64 {
    AuthFrontendClient::new(client.clone())
        .sign_in(&SignInRequest {
            credentials: Some(Credentials::Password(Password {
                name: name.into(),
                password: PASSWORD.into(),
                pairing_token,
                ..Default::default()
            })),
            ..Default::default()
        })
        .await
        .unwrap()
        .profile
        .unwrap()
        .device_id
}

async fn devices(client: &Client) -> (Device, Vec<Device>) {
    let res = ProfileFrontendClient::new(client.clone())
        .list_devices(&ListDevicesRequest {})
        .await
        .unwrap();
    (res.current_device.unwrap(), res.devices)
}

/// The invitation the bootstrap API at `addr` vends for network `net`,
/// once it answers 200.
async fn invitation(addr: SocketAddr, net: &[u8]) -> InvitationV0 {
    let path = format!("/api/v1/invitation/{}", BASE64URL_NOPAD.encode(net));
    let reply = eventually("the relay's invitation", STEP, || async {
        let reply = request(addr, "GET", &path).await;
        (reply.status == 200).then_some(reply)
    })
    .await;
    reply.check("the invitation", "application/protobuf", "no-store");
    let invitation = Invitation::decode(reply.body.as_slice()).unwrap();
    InvitationV0::decode(invitation.data.as_slice()).unwrap()
}

/// Reads the event stream at `addr` until a change names network `net`.
async fn events_name(addr: SocketAddr, net: &[u8]) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET /api/v1/directory/events HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    let mut head = None;
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let n = s.read(&mut chunk).await.unwrap();
        assert!(n > 0, "the event stream ended");
        buf.extend_from_slice(&chunk[..n]);
        if head.is_none() {
            let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let h = String::from_utf8(buf.drain(..at + 4).collect()).unwrap();
            assert!(h.starts_with("HTTP/1.1 200 OK\r\n"), "{h}");
            head = Some(h);
        }
        while let Ok(len) = prost::decode_length_delimiter(buf.as_slice()) {
            let at = prost::length_delimiter_len(len);
            if buf.len() < at + len {
                break;
            }
            let msg = FrontendWatchListingsResponse::decode(&buf[at..at + len]).unwrap();
            buf.drain(..at + len);
            let named = msg.events.into_iter().any(|e| match e.event {
                Some(WatchEvent::Change(c)) => c
                    .listings
                    .and_then(|l| l.network)
                    .is_some_and(|n| n.key == net),
                _ => false,
            });
            if named {
                return;
            }
        }
    }
}

#[test]
fn a_relay_signed_in_over_its_api_serves_its_profiles_networks() {
    run(async {
        tokio::time::timeout(StdDuration::from_secs(420), async {
            let mut steps = Steps(Instant::now());
            let home = service().await;
            let home_ui = connect_ui(&home).await;
            let home_client = home_ui.client.clone();
            let signed_up = AuthFrontendClient::new(home_client.clone())
                .sign_up(&SignUpRequest {
                    name: NAME.into(),
                    password: PASSWORD.into(),
                    ..Default::default()
                })
                .await
                .unwrap();
            let profile_key = signed_up.profile.unwrap().key.unwrap().public;
            let network = NetworkFrontendClient::new(home_client.clone())
                .create_server(&CreateServerRequest {
                    name: "streams".into(),
                    ..Default::default()
                })
                .await
                .unwrap()
                .network
                .unwrap();
            assert!(network.owned);
            let net = network_key(network.certificate.as_ref().unwrap());
            let home_uri = home.node_info().unwrap().ws_uri.unwrap();
            let bootstrap = BootstrapFrontendClient::new(home_client.clone())
                .create_client(&CreateBootstrapClientRequest {
                    client_options: Some(
                        create_bootstrap_client_request::ClientOptions::WebsocketOptions(
                            BootstrapClientWebSocketOptions {
                                url: home_uri,
                                insecure_skip_verify_tls: false,
                            },
                        ),
                    ),
                })
                .await
                .unwrap()
                .bootstrap_client
                .unwrap();
            steps.done("home signs the profile up and creates its network");

            let dir = dir("fleet");
            let db = dir.join("relay.redb");
            let relay = Svc::start(relay_config(&db)).await.unwrap();
            assert!(relay.node_info().is_none());
            let addr = relay.addr(Service::Hls).unwrap();
            let path = format!("/api/v1/invitation/{}", BASE64URL_NOPAD.encode(&net));
            assert_eq!(request(addr, "GET", &path).await.status, 503);
            let events = request(addr, "GET", "/api/v1/directory/events").await;
            assert_eq!(events.status, 503);
            steps.done("a relay without a profile answers 503");

            let token = ReplicationFrontendClient::new(home_client.clone())
                .create_pairing_token(&CreatePairingTokenRequest {
                    network_id: network.id,
                    bootstrap_id: bootstrap.id,
                })
                .await
                .unwrap()
                .token
                .unwrap();
            let [paired] = token.networks.clone().try_into().unwrap();
            assert!(paired.owned && paired.server_config.is_none());
            let relay_ui = connect_ui(&relay).await;
            let relay_device = sign_in(&relay_ui.client, "", Some(token)).await;
            assert!(relay.node_info().is_some());
            let (current, _) = devices(&relay_ui.client).await;
            assert_eq!(
                (current.id, current.device.as_str()),
                (relay_device, DEVICE)
            );
            steps.done("the relay signs in with home's pairing token");

            let v0 = invitation(addr, &net).await;
            let chain = CertificateChain::decode(v0.certificate.as_ref().unwrap()).unwrap();
            assert_eq!(chain.network_key(), net.as_slice());
            let [client] = v0.bootstrap_clients.try_into().unwrap();
            let Some(ClientOptions::WebsocketOptions(ws)) = client.client_options else {
                panic!("a bootstrap client without a WebSocket URL");
            };
            assert_eq!(
                ws.url,
                format!("{WS_URL}/{}", HEXLOWER.encode(&profile_key))
            );
            let other = BASE64URL_NOPAD.encode(&[3; 32]);
            let elsewhere = request(addr, "GET", &format!("/api/v1/invitation/{other}")).await;
            assert_eq!(elsewhere.status, 503);
            tokio::time::timeout(STEP, events_name(addr, &net))
                .await
                .expect("the event stream names the network");
            steps.done("the relay's bootstrap API serves the profile's network");

            let at_home = eventually("the relay's device at home", REPLICATION, || async {
                let (_, others) = devices(&home_client).await;
                others.into_iter().find(|d| d.id == relay_device)
            })
            .await;
            assert_eq!(at_home.device, DEVICE);
            steps.done("home holds the relay's named device record");

            relay.stop().await;
            let relay = restart(Config {
                device: None,
                ..relay_config(&db)
            })
            .await;
            let addr = relay.addr(Service::Hls).unwrap();
            assert_eq!(request(addr, "GET", &path).await.status, 503);
            let relay_ui = connect_ui(&relay).await;
            assert_eq!(sign_in(&relay_ui.client, NAME, None).await, relay_device);
            let (current, _) = devices(&relay_ui.client).await;
            assert_eq!(
                (current.id, current.device.as_str()),
                (relay_device, DEVICE)
            );
            invitation(addr, &net).await;
            steps.done("the restarted relay signs in by password and serves again");

            ProfileFrontendClient::new(home_client.clone())
                .delete_device(&DeleteDeviceRequest { id: relay_device })
                .await
                .unwrap();
            let (_, others) = devices(&home_client).await;
            assert!(others.iter().all(|d| d.id != relay_device));
            steps.done("home deletes the relay's device");

            relay.stop().await;
            home.stop().await;
            let _ = std::fs::remove_dir_all(&dir);
        })
        .await
        .expect("the scenario finishes in time");
    });
}
