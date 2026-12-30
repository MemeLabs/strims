// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The service's API over real WebSockets: its path, its session cookie,
//! and the frontends a sign-in binds.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use strims_proto::ErrorCoded;
use strims_proto::auth::v1::{
    AuthFrontendClient, SignInRequest, SignUpRequest, linked_profile, sign_in_request,
};
use strims_proto::network::v1::bootstrap::{BootstrapFrontendClient, GetConfigRequest};
use strims_proto::network::v1::{ListNetworksRequest, NetworkFrontendClient};
use strims_proto::vnic::v1::{
    GetWebRtcListenRequest, SetWebRtcListenRequest, WebRtcFrontendClient,
};
use support::*;

#[test]
fn the_api_answers_only_at_its_path() {
    run(async {
        let svc = service().await;
        assert!(connect_at(&svc, "/nope", None).await.is_err());
        let ui = connect_ui(&svc).await;
        let set = ui.set_cookie.as_deref().unwrap();
        assert!(set.starts_with("session_key="), "{set}");
        for attr in ["Max-Age=2592000", "HttpOnly", "Secure", "SameSite=None"] {
            assert!(set.contains(attr), "{set}");
        }

        // Before a sign-in, only the auth service answers.
        let networks = NetworkFrontendClient::new(ui.client.clone());
        assert!(networks.list(&ListNetworksRequest {}).await.is_err());
        AuthFrontendClient::new(ui.client.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "pw".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(networks.list(&ListNetworksRequest {}).await.is_ok());
        let config = BootstrapFrontendClient::new(ui.client.clone())
            .get_config(&GetConfigRequest {})
            .await
            .unwrap();
        assert!(config.config.is_some());
        let info = svc.node_info().unwrap();
        assert!(info.ws_uri.unwrap().starts_with("ws://127.0.0.1:"));
        svc.stop().await;
    });
}

#[test]
fn session_cookies_persist_logins() {
    run(async {
        let svc = service().await;
        let ui = connect_ui(&svc).await;
        let cookie = ui.cookie();
        let res = AuthFrontendClient::new(ui.client.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "pw".into(),
                persist_session: false,
                persist_login: true,
            })
            .await
            .unwrap();
        let Some(linked_profile::Credentials::Token(token)) =
            res.linked_profile.unwrap().credentials
        else {
            panic!("a connection with a session key gets a token");
        };
        let sign_in = SignInRequest {
            credentials: Some(sign_in_request::Credentials::Token(
                sign_in_request::Token {
                    profile_id: token.profile_id,
                    token: token.token.clone(),
                    eol: token.eol,
                },
            )),
            ..Default::default()
        };

        // The browser sends the cookie back, and keeps the same key.
        let again = connect_at(&svc, "/api", Some(&cookie)).await.unwrap();
        assert_eq!(again.cookie(), cookie);
        let profile = AuthFrontendClient::new(again.client.clone())
            .sign_in(&sign_in)
            .await
            .unwrap()
            .profile
            .unwrap();
        assert_eq!(profile.name, "alice");

        // Without it, the token doesn't open.
        let other = connect_ui(&svc).await;
        assert_ne!(other.cookie(), cookie);
        assert!(
            AuthFrontendClient::new(other.client.clone())
                .sign_in(&sign_in)
                .await
                .is_err()
        );
        svc.stop().await;
    });
}

#[test]
fn the_webrtc_listen_addresses_change_while_the_node_runs() {
    run(async {
        let mut config = local_config();
        config.app.webrtc = strims_node::WebRtcConfig::local(["127.0.0.1:0".to_owned()]);
        let svc = strims_svc::Svc::start(config).await.unwrap();
        let ui = connect_ui(&svc).await;
        AuthFrontendClient::new(ui.client.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "pw".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let webrtc = WebRtcFrontendClient::new(ui.client.clone());
        let get = || async {
            let r = webrtc.get_listen(&GetWebRtcListenRequest {}).await;
            r.unwrap().sockets
        };
        let set = |address: &str| {
            let req = SetWebRtcListenRequest {
                addresses: vec![address.to_owned()],
                close_links: false,
            };
            let webrtc = &webrtc;
            async move { webrtc.set_listen(&req).await }
        };
        let before = get().await;
        assert_eq!(before.len(), 1);

        let after = set("127.0.0.1:0").await.unwrap().sockets;
        assert_eq!(after.len(), 1, "no link holds the old socket");
        assert_ne!(after, before);
        assert_eq!(get().await, after);

        for bad in ["localhost:1", "0.0.0.0:0"] {
            let e = set(bad).await.unwrap_err();
            let code = strims_proto::node::errors::ErrorCode::Config;
            assert_eq!(e.code(), i32::from(code), "{bad}: {e}");
        }
        assert_eq!(get().await, after);
        svc.stop().await;
    });
}

#[test]
fn an_in_process_connection_needs_no_server() {
    run(async {
        let svc = strims_svc::Svc::start(strims_svc::Config {
            servers: Vec::new(),
            ..Default::default()
        })
        .await
        .unwrap();
        let ui = svc.connect([7; 32]);
        let networks = NetworkFrontendClient::new(ui.clone());
        assert!(networks.list(&ListNetworksRequest {}).await.is_err());
        let res = AuthFrontendClient::new(ui.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "pw".into(),
                persist_session: false,
                persist_login: true,
            })
            .await
            .unwrap();
        assert!(networks.list(&ListNetworksRequest {}).await.is_ok());

        // The key that sealed the token opens it, and no other does.
        let Some(linked_profile::Credentials::Token(token)) =
            res.linked_profile.unwrap().credentials
        else {
            panic!("a connection with a session key gets a token");
        };
        let sign_in = SignInRequest {
            credentials: Some(sign_in_request::Credentials::Token(
                sign_in_request::Token {
                    profile_id: token.profile_id,
                    token: token.token,
                    eol: token.eol,
                },
            )),
            ..Default::default()
        };
        let other = AuthFrontendClient::new(svc.connect([8; 32]));
        assert!(other.sign_in(&sign_in).await.is_err());
        let again = AuthFrontendClient::new(svc.connect([7; 32]));
        assert!(again.sign_in(&sign_in).await.is_ok());
        svc.stop().await;
    });
}
