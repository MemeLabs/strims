// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node session factory on real localhost sockets: a signed-in
//! profile's node starts with its listeners and WebRTC sockets, a second
//! profile is refused while it runs, binding a session serves every
//! frontend, and the node runs under the profile's vnic config within the
//! factory's ceilings.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::rc::Rc;

use prost_reflect::DescriptorPool;
use strims_base::rng::det_rng;
use strims_dao::auth::{self, ProfileKey};
use strims_dao::schema::vnic::{DEFAULT_MAX_PEERS, VnicConfig};
use strims_dao::{ProfileStore, Singleton};
use strims_kv::MemoryKv;
use strims_node::app::{
    AppConfig, FRONTEND_SERVICES, NodeFactory, NodeTimer, StartError, WsListen,
};
use strims_node::{Clock, Node, SystemClock, TokioNet, WebRtcConfig, WebRtcSocket};
use strims_proto::vnic::v1::Config as VnicRecord;
use strims_qos::DEFAULT_RATE_LIMIT;
use strims_rpc::Router;
use strims_session::{Manager, SessionFactory};
use tokio::task::LocalSet;

#[test]
fn one_profile_runs_per_process_with_every_frontend_bound() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(LocalSet::new().run_until(async {
        let kv = MemoryKv::new();
        let mut rng = det_rng(1);
        let now = SystemClock.now();
        let (alice, _) = auth::sign_up(&kv, "alice", "pw", "test", &mut rng, now)
            .await
            .unwrap();
        let (bob, _) = auth::sign_up(&kv, "bob", "pw", "test", &mut rng, now)
            .await
            .unwrap();
        let config = AppConfig {
            tcp_listen: Some("127.0.0.1:0".into()),
            ws_listen: Some(WsListen::Bind("127.0.0.1:0".into())),
            webrtc: WebRtcConfig::local(["127.0.0.1:0".to_owned()]),
            allow_insecure_ws: true,
            ..AppConfig::default()
        };
        let factory = NodeFactory::new(TokioNet, SystemClock, config);
        let manager = Rc::new(Manager::new(
            kv,
            factory,
            NodeTimer(SystemClock),
            "test",
            det_rng(2),
        ));

        let (session, runtime) = manager.get_or_create(&alice).await.unwrap();
        let info = manager.factory().running().unwrap();
        let ws_uri = info.ws_uri.unwrap();
        assert!(ws_uri.starts_with("ws://127.0.0.1:"), "{ws_uri}");
        let sockets = runtime.node().webrtc_sockets().await.unwrap();
        let [WebRtcSocket { addr: udp, .. }] = sockets[..] else {
            panic!("one webrtc socket: {sockets:?}");
        };
        assert!(udp.ip().is_loopback() && udp.port() != 0, "{udp}");
        assert_eq!(runtime.node().ws_uri(), Some(ws_uri.as_str()));
        let (_, again) = manager.get_or_create(&alice).await.unwrap();
        assert!(Rc::ptr_eq(&runtime, &again));

        assert!(matches!(
            manager.get_or_create(&bob).await,
            Err(StartError::ProfileRunning)
        ));

        let router = Router::new();
        manager.factory().bind(&runtime, &session, &router);
        let pool = DescriptorPool::decode(strims_proto::FILE_DESCRIPTOR_SET).unwrap();
        for name in FRONTEND_SERVICES {
            let service = pool
                .get_service_by_name(name)
                .unwrap_or_else(|| panic!("{name} isn't in the schema"));
            for method in service.methods() {
                let method = method.full_name();
                assert!(router.contains(method), "{method} isn't bound");
            }
        }
    }));
}

type TestManager = Manager<MemoryKv, NodeFactory<TokioNet, SystemClock>, NodeTimer<SystemClock>>;

fn run_local(f: impl Future<Output = ()>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(LocalSet::new().run_until(f));
}

fn vnic(upload: u64, peers: u32) -> VnicRecord {
    VnicRecord {
        max_upload_bytes_per_second: upload,
        max_peers: peers,
    }
}

/// A manager on a factory with `config`, and a profile whose store holds
/// `stored`.
async fn manager(config: AppConfig, stored: Option<VnicRecord>) -> (TestManager, ProfileKey) {
    let kv = MemoryKv::new();
    let now = SystemClock.now();
    let (alice, _) = auth::sign_up(&kv, "alice", "pw", "test", &mut det_rng(1), now)
        .await
        .unwrap();
    if let Some(stored) = stored {
        let store = ProfileStore::open(kv.clone(), alice.id, alice.storage_key(), det_rng(3), now)
            .await
            .unwrap();
        let mut tx = store.write(now).await.unwrap();
        VnicConfig::set(&mut tx, stored).await.unwrap();
        tx.commit().await.unwrap();
    }
    let factory = NodeFactory::new(TokioNet, SystemClock, config);
    let manager = Manager::new(kv, factory, NodeTimer(SystemClock), "test", det_rng(2));
    (manager, alice)
}

/// The vnic limits of the profile's node once its session starts.
async fn limits_at_start(config: AppConfig, stored: Option<VnicRecord>) -> (u64, usize) {
    let (manager, alice) = manager(config, stored).await;
    let (_, runtime) = manager.get_or_create(&alice).await.unwrap();
    runtime.node().vnic_limits().await.unwrap()
}

/// Waits for `node` to run under `want`.
async fn wait_for_limits(node: &Node, want: (u64, usize)) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let got = node.vnic_limits().await.unwrap();
        if got == want {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the node runs under {got:?}, not {want:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[test]
fn a_vnic_config_stored_before_start_is_in_effect_at_start() {
    run_local(async {
        let default = (DEFAULT_RATE_LIMIT, DEFAULT_MAX_PEERS as usize);
        assert_eq!(limits_at_start(AppConfig::default(), None).await, default);
        let stored = Some(vnic(1_000_000, 7));
        assert_eq!(
            limits_at_start(AppConfig::default(), stored).await,
            (1_000_000, 7)
        );
        // a stored 0 is unlimited, and so is any cap past QoS's largest
        let unlimited = (DEFAULT_RATE_LIMIT, i32::MAX as usize);
        let stored = Some(vnic(0, 0));
        assert_eq!(
            limits_at_start(AppConfig::default(), stored).await,
            unlimited
        );
        let stored = Some(vnic(u64::MAX, 0));
        assert_eq!(
            limits_at_start(AppConfig::default(), stored).await,
            unlimited
        );
    });
}

#[test]
fn a_ceiling_caps_a_larger_stored_vnic_config() {
    run_local(async {
        let config = AppConfig {
            max_upload: Some(500_000),
            max_peers: Some(3),
            ..AppConfig::default()
        };
        let (manager, alice) = manager(config, Some(vnic(1_000_000, 7))).await;
        let (session, runtime) = manager.get_or_create(&alice).await.unwrap();
        let node = runtime.node();
        assert_eq!(node.vnic_limits().await.unwrap(), (500_000, 3));

        // the running node follows the config, still under the ceilings
        let mut tx = session.store.write(SystemClock.now()).await.unwrap();
        VnicConfig::set(&mut tx, vnic(100_000, 50)).await.unwrap();
        tx.commit().await.unwrap();
        wait_for_limits(node, (100_000, 3)).await;
        let mut tx = session.store.write(SystemClock.now()).await.unwrap();
        VnicConfig::set(&mut tx, vnic(0, 0)).await.unwrap();
        tx.commit().await.unwrap();
        wait_for_limits(node, (500_000, 3)).await;

        manager.factory().set_max_upload(Some(50_000));
        wait_for_limits(node, (50_000, 3)).await;
        manager.factory().set_max_upload(None);
        wait_for_limits(node, (DEFAULT_RATE_LIMIT, 3)).await;
    });
}

#[test]
fn a_node_behind_a_served_listener_advertises_it_and_takes_its_links_while_it_runs() {
    run_local(async {
        let served = "127.0.0.1:8443".parse().unwrap();
        let config = AppConfig {
            ws_listen: Some(WsListen::Served {
                addr: served,
                secure: true,
            }),
            ..AppConfig::default()
        };
        let (manager, alice) = manager(config, None).await;
        let ingress = manager.factory().link_ingress().clone();
        let (_, runtime) = manager.get_or_create(&alice).await.unwrap();
        let info = manager.factory().running().unwrap();
        assert_eq!(info.ws_addr, Some(served));
        let ws_uri = info.ws_uri.unwrap();
        let hex = ws_uri
            .strip_prefix("wss://127.0.0.1:8443/")
            .unwrap_or_else(|| panic!("{ws_uri}"));
        let key: [u8; 32] = std::array::from_fn(|i| {
            u8::from_str_radix(hex.get(2 * i..2 * i + 2).unwrap(), 16).unwrap()
        });
        // The node takes its links once its task starts.
        let started = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !ingress.routes(&key) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        });
        started.await.expect("the node starts");
        assert!(!ingress.routes(&[0; 32]));

        runtime.node().shutdown().await.unwrap();
        assert!(!ingress.routes(&key));
    });
}
