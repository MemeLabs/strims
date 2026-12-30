// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A node driven as an app drives it.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::{StreamExt, sink, stream};
use strims_mobile::{Node, NodeConnection, NodeError};
use strims_proto::auth::v1::{
    AuthFrontendClient, SignInRequest, SignUpRequest, linked_profile, sign_in_request,
};
use strims_proto::video::v1::{HlsEgressClient, HlsEgressIsSupportedRequest};
use strims_proto::vnic::v1::{SetWebRtcListenRequest, WebRtcFrontendClient};
use strims_rpc::Client;
use tokio::task::{LocalSet, spawn_local};

struct Store(PathBuf);

impl Store {
    fn new(name: &str) -> Store {
        let path = std::env::temp_dir().join(format!("strims-{name}-{}.redb", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Store(path)
    }

    fn start(&self) -> Result<Arc<Node>, NodeError> {
        Node::start(
            self.0.to_str().unwrap().to_owned(),
            "phone".to_owned(),
            false,
        )
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn client(connection: Arc<NodeConnection>) -> Client {
    let reader = stream::unfold(connection.clone(), |c| async move {
        Some((Ok::<_, NodeError>(c.receive().await?), c))
    });
    let writer = sink::unfold(connection, |c, call: Vec<u8>| async move {
        c.send(call)?;
        Ok(c)
    });
    let (client, connection) = strims_rpc::connect(
        strims_rpc::Config::frontend(),
        reader.boxed_local(),
        Box::pin(writer),
        None,
    );
    spawn_local(connection);
    client
}

fn run(f: impl Future<Output = ()>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(LocalSet::new().run_until(f));
}

#[test]
fn a_profile_signs_in_with_its_key_after_a_restart() {
    let store = Store::new("restart");
    run(async {
        let node = store.start().unwrap();
        let connection = node.connect().unwrap();
        let client = client(connection.clone());
        let res = AuthFrontendClient::new(client.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "hunter2".into(),
                persist_login: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let Some(linked_profile::Credentials::Key(key)) = res.linked_profile.unwrap().credentials
        else {
            unreachable!("a persisted sign-up gives the key")
        };
        let hls = HlsEgressClient::new(client)
            .is_supported(&HlsEgressIsSupportedRequest {})
            .await
            .unwrap();
        assert!(hls.supported);

        node.stop();
        assert_eq!(connection.receive().await, None);
        assert!(matches!(connection.send(vec![0]), Err(NodeError::Closed)));
        assert!(matches!(node.connect(), Err(NodeError::Stopped)));

        let node = store.start().unwrap();
        let res = AuthFrontendClient::new(self::client(node.connect().unwrap()))
            .sign_in(&SignInRequest {
                credentials: Some(sign_in_request::Credentials::Key(sign_in_request::Key {
                    profile_id: key.profile_id,
                    profile_key: key.profile_key,
                })),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(res.profile.unwrap().name, "alice");
    });
}

/// A node started without a network takes the device's address when it has
/// one.
#[test]
fn webrtc_moves_from_loopback_to_the_addresses_given() {
    let store = Store::new("listen");
    run(async {
        let node = store.start().unwrap();
        node.set_max_upload(Some(50_000)).unwrap();
        let client = client(node.connect().unwrap());
        AuthFrontendClient::new(client.clone())
            .sign_up(&SignUpRequest {
                name: "alice".into(),
                password: "hunter2".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let res = WebRtcFrontendClient::new(client)
            .set_listen(&SetWebRtcListenRequest {
                addresses: vec!["127.0.0.2:0".into()],
                close_links: true,
            })
            .await
            .unwrap();
        let live: Vec<_> = res.sockets.iter().filter(|s| !s.draining).collect();
        assert_eq!(live.len(), 1, "{:?}", res.sockets);
        assert!(live[0].address.starts_with("127.0.0.2:"), "{live:?}");
        node.stop();
        assert!(matches!(node.set_max_upload(None), Err(NodeError::Stopped)));
    });
}

#[test]
fn a_store_opens_once_at_a_time() {
    let store = Store::new("lock");
    let node = store.start().unwrap();
    assert!(matches!(store.start(), Err(NodeError::Start(_))));
    node.stop();
    store.start().unwrap();
}
