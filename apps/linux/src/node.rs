// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's thread: a tokio runtime with [`Svc`] and the connections to
//! it and to remote services. The API is served to this process alone; the
//! node opens no port for it.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::thread::JoinHandle;

use strims_rpc::Client;
use strims_svc::{Config, Db, Svc, cli};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{LocalSet, spawn_local};

use crate::api::{Api, ApiError, Job};

/// Where a session's API is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Server {
    /// The node in this process.
    Local,
    /// A service's `ws://` or `wss://` URL.
    Remote(String),
}

impl Server {
    /// The server a linked profile names; an empty address is this process.
    pub fn from_address(address: &str) -> Server {
        match address.trim() {
            "" => Server::Local,
            url => Server::Remote(url.to_owned()),
        }
    }
}

type Connected = oneshot::Sender<Result<mpsc::UnboundedSender<Job>, ApiError>>;

/// The node's thread. Dropping it stops the node, and waits until its store
/// is closed.
pub struct Node {
    requests: Option<mpsc::UnboundedSender<(Server, Connected)>>,
    thread: Option<JoinHandle<()>>,
}

impl Node {
    /// Starts the thread. The node's store opens with the first local
    /// connection.
    pub fn start(db: Db, session_key: [u8; 32]) -> std::io::Result<Node> {
        let (requests, rx) = mpsc::unbounded_channel();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = std::thread::Builder::new()
            .name("strims-node".into())
            .spawn(move || rt.block_on(LocalSet::new().run_until(serve(rx, db, session_key))))?;
        Ok(Node {
            requests: Some(requests),
            thread: Some(thread),
        })
    }

    /// Connects to `server`'s API.
    pub async fn connect(&self, server: Server) -> Result<Api, ApiError> {
        let stopped = || ApiError::new("the node stopped");
        let (tx, rx) = oneshot::channel();
        self.requests
            .as_ref()
            .ok_or_else(stopped)?
            .send((server, tx))
            .map_err(|_| stopped())?;
        Ok(Api::connection(rx.await.map_err(|_| stopped())??))
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn serve(
    mut requests: mpsc::UnboundedReceiver<(Server, Connected)>,
    db: Db,
    session_key: [u8; 32],
) {
    let mut svc: Option<Svc> = None;
    while let Some((server, reply)) = requests.recv().await {
        let client = match server {
            Server::Local => {
                let started = match svc.take() {
                    Some(svc) => Ok(svc),
                    None => Svc::start(config(db.clone())).await,
                };
                match started {
                    Ok(started) => {
                        let client = started.connect(session_key);
                        svc = Some(started);
                        Ok(client)
                    }
                    Err(e) => Err(ApiError::new(e.to_string())),
                }
            }
            Server::Remote(url) => cli::dial(&url, None).await.map_err(ApiError::new),
        };
        let _ = reply.send(client.map(serve_jobs));
    }
    if let Some(svc) = svc {
        svc.stop().await;
    }
}

/// Runs the jobs sent for `client` until their senders are gone.
fn serve_jobs(client: Client) -> mpsc::UnboundedSender<Job> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
    spawn_local(async move {
        while let Some(job) = rx.recv().await {
            job(&client);
        }
    });
    tx
}

/// The desktop's node: no HTTP server, and WebRTC for links to browsers
/// while the host has a network.
fn config(db: Db) -> Config {
    let mut config = Config {
        servers: Vec::new(),
        db,
        ..Config::default()
    };
    let webrtc = &mut config.app.webrtc;
    webrtc.listen = host_addresses()
        .map(|ip| SocketAddr::new(ip, 0).to_string())
        .collect();
    webrtc.enabled = !webrtc.listen.is_empty();
    config
}

/// The addresses the host's default routes send from: ICE's host candidates
/// need concrete ones. Connecting a UDP socket sends nothing, and the peers
/// are the documentation's.
fn host_addresses() -> impl Iterator<Item = IpAddr> {
    [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")]
        .into_iter()
        .filter_map(|(any, peer)| {
            let socket = UdpSocket::bind(any).ok()?;
            socket.connect(peer).ok()?;
            Some(socket.local_addr().ok()?.ip())
        })
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
}

/// The store's path under the user's data directory.
pub fn store_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("strims.redb")
}
