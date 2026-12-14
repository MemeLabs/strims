// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A service's servers: one server serving the API, the node's links, HLS
//! and the bootstrap API on one port, plain and over TLS, and a relay's
//! split, its API on a server of its own that the public one doesn't
//! answer for; and their connections shared fairly by source.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::net::SocketAddr;

use data_encoding::HEXLOWER;
use strims_proto::auth::v1::{AuthFrontendClient, SignUpRequest};
use strims_proto::metrics::v1::{LinkKind, MetricsFrontendClient, ReadMetricsRequest};
use strims_proto::network::v1::bootstrap::{
    BootstrapClientWebSocketOptions, BootstrapFrontendClient, CreateBootstrapClientRequest,
    create_bootstrap_client_request,
};
use strims_svc::{BootstrapConfig, Config, ServerConfig, Service, Svc, TlsConfig};
use support::tls::{TestCert, connect_wss, dir, get_on, h2_from, request_h2};
use support::video::{STEP, request, request_from};
use support::*;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite;

/// A port the OS had free.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The bootstrap API's config, its invitations dialing `ws_url`.
fn bootstrap(ws_url: String) -> Option<BootstrapConfig> {
    Some(BootstrapConfig {
        networks: Vec::new(),
        ws_url,
    })
}

/// Signs `name` up on `ui`; its profile's public key.
async fn sign_up(ui: &Ui, name: &str) -> Vec<u8> {
    let res = AuthFrontendClient::new(ui.client.clone())
        .sign_up(&SignUpRequest {
            name: name.into(),
            password: "pw".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    res.profile.unwrap().key.unwrap().public
}

/// Bootstraps a new profile on `config`'s service to `uri` and waits for
/// its WebSocket link to `to`'s node; the service.
async fn link_to(config: Config, uri: &str, to: &Svc) -> Svc {
    let svc = Svc::start(config).await.unwrap();
    let ui = connect_ui(&svc).await;
    sign_up(&ui, "bob").await;
    BootstrapFrontendClient::new(ui.client.clone())
        .create_client(&CreateBootstrapClientRequest {
            client_options: Some(
                create_bootstrap_client_request::ClientOptions::WebsocketOptions(
                    BootstrapClientWebSocketOptions {
                        url: uri.to_owned(),
                        insecure_skip_verify_tls: false,
                    },
                ),
            ),
        })
        .await
        .unwrap();
    let to = to.node_info().unwrap().host_id.to_bytes().to_vec();
    let metrics = MetricsFrontendClient::new(ui.client.clone());
    eventually("a WebSocket link to the served node", STEP, || async {
        let m = metrics
            .read_metrics(&ReadMetricsRequest::default())
            .await
            .ok()?;
        let links = m.metrics?.node?.links;
        links
            .iter()
            .any(|l| l.host_id == to && l.kind == LinkKind::Ws as i32)
            .then_some(())
    })
    .await;
    svc
}

/// The HTTP status of a refused WebSocket upgrade at `url`.
async fn refused(url: &str) -> u16 {
    match tokio_tungstenite::connect_async(url).await {
        Err(tungstenite::Error::Http(r)) => r.status().as_u16(),
        Err(e) => panic!("{url}: {e}"),
        Ok(_) => panic!("{url}: upgraded"),
    }
}

#[test]
fn one_server_serves_the_api_links_hls_and_the_bootstrap_api() {
    run(async {
        let port = free_port();
        let alice = Svc::start(Config {
            servers: vec![ServerConfig::new(format!("127.0.0.1:{port}"), Service::ALL)],
            bootstrap: bootstrap(format!("ws://127.0.0.1:{port}")),
            ..local_config()
        })
        .await
        .unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        for service in Service::ALL {
            assert_eq!(alice.addr(service), Some(addr), "{service}");
        }
        assert_eq!(alice.hls_base_url(), format!("http://{addr}"));
        let key = HEXLOWER.encode(&sign_up(&connect_ui(&alice).await, "alice").await);
        let info = alice.node_info().unwrap();
        let uri = format!("ws://{addr}/{key}");
        assert_eq!(info.ws_uri.as_deref(), Some(uri.as_str()));
        assert_eq!(info.ws_addr, Some(addr));

        // HLS and the bootstrap API answer their paths.
        assert_eq!(request(addr, "GET", "/hls/x").await.status, 400);
        let api = request(addr, "GET", "/api/v1/invitation/x").await;
        assert!(api.header("content-security-policy").is_some());
        assert_eq!(request(addr, "GET", "/nope").await.status, 404);
        // A link's path upgrades only to the running node.
        let other = HEXLOWER.encode(&[1; 32]);
        assert_eq!(refused(&format!("ws://{addr}/{other}")).await, 404);
        let plain_get = request(addr, "GET", &format!("/{key}")).await;
        assert_eq!(plain_get.status, 400);

        let bob = link_to(local_config(), &uri, &alice).await;
        bob.stop().await;
        alice.stop().await;
    });
}

#[test]
fn one_tls_server_serves_wss_links_beside_https_hls_and_the_api() {
    run(async {
        let dir = dir("servers-tls");
        let cert = TestCert::new(&["localhost", "127.0.0.1"]);
        let (cert_path, key_path) = cert.write(&dir, 0);
        let alice = Svc::start(Config {
            servers: vec![ServerConfig {
                tls: Some(TlsConfig::new(&cert_path, &key_path)),
                ..ServerConfig::new("127.0.0.1:0", [Service::Api, Service::Links, Service::Hls])
            }],
            ..local_config()
        })
        .await
        .unwrap();
        let addr = alice.addr(Service::Links).unwrap();
        let ui = connect_wss(&alice, &cert.client(&[]), "localhost")
            .await
            .unwrap();
        let key = HEXLOWER.encode(&sign_up(&ui, "alice").await);
        let uri = format!("wss://{addr}/{key}");
        assert_eq!(alice.node_info().unwrap().ws_uri, Some(uri.clone()));
        // A client that offers HTTP/2 takes it for HLS on the same port.
        let h2 = cert.client(&[b"h2", b"http/1.1"]);
        let replies = request_h2(&h2, addr, "localhost", &["/nope"]).await;
        assert_eq!(replies[0].status, 404);

        let mut config = local_config();
        config.app.tls_roots = vec![cert.der.clone()];
        let bob = link_to(config, &uri, &alice).await;
        bob.stop().await;
        alice.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn a_relays_public_server_doesnt_answer_for_its_api() {
    run(async {
        let public_port = free_port();
        let relay = Svc::start(Config {
            servers: vec![
                ServerConfig::new("127.0.0.1:0", [Service::Api]),
                ServerConfig::new(
                    format!("127.0.0.1:{public_port}"),
                    [Service::Links, Service::Hls, Service::Bootstrap],
                ),
            ],
            bootstrap: bootstrap(format!("ws://127.0.0.1:{public_port}")),
            ..local_config()
        })
        .await
        .unwrap();
        let control = relay.addr(Service::Api).unwrap();
        let public = relay.addr(Service::Hls).unwrap();
        assert_ne!(control, public);
        assert_eq!(public.port(), public_port);

        // The public server takes no API upgrade, and the control server
        // nothing but.
        assert_eq!(refused(&format!("ws://{public}/api")).await, 404);
        assert_eq!(request(control, "GET", "/hls/x").await.status, 404);
        let invitation = request(control, "GET", "/api/v1/invitation/x").await;
        assert_eq!(invitation.status, 404);
        let key = HEXLOWER.encode(&sign_up(&connect_ui(&relay).await, "relay").await);
        assert_eq!(refused(&format!("ws://{control}/{key}")).await, 404);
        assert_eq!(request(public, "GET", "/hls/x").await.status, 400);

        let uri = format!("ws://{public}/{key}");
        assert_eq!(relay.node_info().unwrap().ws_uri, Some(uri.clone()));
        let viewer = link_to(local_config(), &uri, &relay).await;
        viewer.stop().await;
        relay.stop().await;
    });
}

/// Whether the server closes or resets `s` within [`STEP`].
async fn closes(s: &mut TcpStream) -> bool {
    let mut rest = Vec::new();
    tokio::time::timeout(STEP, s.read_to_end(&mut rest))
        .await
        .is_ok()
}

/// Whether `s` stays open, the server sending nothing, for 200 ms.
async fn stays_open(s: &mut TcpStream) -> bool {
    let mut byte = [0u8; 1];
    let wait = std::time::Duration::from_millis(200);
    tokio::time::timeout(wait, s.read(&mut byte)).await.is_err()
}

#[test]
fn a_slow_source_cant_keep_others_out() {
    run(async {
        let svc = Svc::start(Config {
            max_connections: 8,
            max_connections_per_source: 4,
            ..serving(local_config(), [Service::Hls])
        })
        .await
        .unwrap();
        let addr = svc.addr(Service::Hls).unwrap();
        // Two sources hold every place with connections that send nothing.
        let mut slow = Vec::new();
        for last in [2, 2, 2, 2, 3, 3, 3, 3] {
            slow.push(connect_from(last, addr).await);
        }
        // Another source's request is answered, and the busiest source's
        // oldest slow connection closes: of two as busy, the one that
        // connected last.
        assert_eq!(request_from(4, addr, "GET", "/hls/x").await.status, 400);
        assert!(closes(&mut slow[4]).await);
        assert!(stays_open(&mut slow[0]).await);
        // A source at its own bound pushes out its own oldest.
        assert_eq!(request_from(2, addr, "GET", "/hls/x").await.status, 400);
        assert!(closes(&mut slow[0]).await);
        assert!(stays_open(&mut slow[1]).await);
        assert!(stays_open(&mut slow[5]).await);
        svc.stop().await;
    });
}

#[test]
fn a_full_public_server_leaves_room_on_the_control_server() {
    run(async {
        let dir = dir("servers-isolated");
        let cert = TestCert::new(&["localhost"]);
        let (cert_path, key_path) = cert.write(&dir, 0);
        let relay = Svc::start(Config {
            servers: vec![
                ServerConfig::new("127.0.0.1:0", [Service::Api]),
                ServerConfig {
                    tls: Some(TlsConfig::new(&cert_path, &key_path)),
                    ..ServerConfig::new("127.0.0.1:0", [Service::Hls])
                },
            ],
            max_connections: 2,
            max_connections_per_source: 2,
            ..local_config()
        })
        .await
        .unwrap();
        // The UI's source holds the public server's every place with
        // connections that have made requests.
        let public = relay.addr(Service::Hls).unwrap();
        let h2 = cert.client(&[b"h2"]);
        let mut held = Vec::new();
        for _ in 0..2 {
            let send = h2_from(&h2, 1, public).await;
            assert_eq!(get_on(&send, "/hls/x").await.0, 400);
            held.push(send);
        }
        // The control server's places are its own.
        sign_up(&connect_ui(&relay).await, "relay").await;
        for send in &held {
            assert_eq!(get_on(send, "/hls/x").await.0, 400);
        }
        relay.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn stopping_closes_the_connections_held() {
    run(async {
        let svc = Svc::start(serving(local_config(), [Service::Hls]))
            .await
            .unwrap();
        let addr = svc.addr(Service::Hls).unwrap();
        let mut slow = connect_from(2, addr).await;
        assert!(stays_open(&mut slow).await);
        svc.stop().await;
        // Well before its head is due.
        let mut rest = Vec::new();
        let wait = std::time::Duration::from_secs(2);
        let closed = tokio::time::timeout(wait, slow.read_to_end(&mut rest)).await;
        assert!(closed.is_ok(), "a held connection outlives the service");
    });
}
