// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node in a mobile app's process, and the emotes on its screen
//! ([`EmoteStage`]).
//!
//! A [`Node`] runs the headless service ([`strims_svc::Svc`]) on a thread
//! of its own. The app calls the node's frontend RPC over
//! [`NodeConnection`]s, which carry the bytes a WebSocket to a remote
//! service would, and plays its streams over HLS.
//!
//! HLS is served on a loopback port the system picks, which the device's
//! other apps can reach: a playlist's URL is the secret. The API lets
//! whoever reaches it make profiles and run the node, so no port serves it.
//!
//! WebRTC listens on loopback, which no peer reaches, until the app gives the
//! device's addresses to `WebRTCFrontend.SetListen`.

mod emotes;
mod log;

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc as blocking;

use futures_util::{StreamExt, sink, stream};
use strims_svc::{Config, Db, ServerConfig, Service, Svc};
use tokio::sync::{Mutex, mpsc};
use tokio::task::{LocalSet, spawn_local};

pub use crate::emotes::{
    EmoteFrame, EmoteFrames, EmoteGlyph, EmoteHost, EmoteLayer, EmoteLine, EmoteLineMetrics,
    EmotePiece, EmoteShow, EmoteSize, EmoteStage, EmoteTexture,
};
pub use crate::log::{LogLevel, Logger, set_logger};

uniffi::setup_scaffolding!();

/// The most bytes a connection holds that the node hasn't read: four of the
/// frontend's largest Calls (`strims_rpc::Config::frontend`, 10 MiB).
const MAX_QUEUED_BYTES: usize = 40 * 1024 * 1024;
/// The Calls a connection holds for the app to receive; the node waits for
/// room.
const MAX_QUEUED_CALLS: usize = 64;
/// A thread's stack, as a process's main thread has.
const STACK_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum NodeError {
    #[error("starting the node: {0}")]
    Start(String),
    #[error("the node stopped")]
    Stopped,
    #[error("the connection closed")]
    Closed,
    #[error("the node reads too slowly")]
    Overflow,
}

enum Command {
    Connect(NodeEnd),
    SetMaxUpload(Option<u64>),
    /// Stop; the sender drops once the store is released.
    Stop(blocking::Sender<Infallible>),
}

/// The node's end of a [`NodeConnection`].
struct NodeEnd {
    input: mpsc::UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    output: mpsc::Sender<Vec<u8>>,
}

/// A running node. Dropping it stops the node.
#[derive(uniffi::Object)]
pub struct Node {
    commands: mpsc::UnboundedSender<Command>,
}

#[uniffi::export]
impl Node {
    /// Opens the store at the path `store`, made if missing, and starts the
    /// node; `device` names this one in the profile's list of devices.
    /// `insecure_links` lets it dial `ws://` links, which TLS doesn't protect.
    /// Blocks until it runs. One node opens a store at a time.
    #[uniffi::constructor]
    pub fn start(
        store: String,
        device: String,
        insecure_links: bool,
    ) -> Result<Arc<Node>, NodeError> {
        let config = config(store, device, insecure_links);
        let (commands, inbox) = mpsc::unbounded_channel();
        let (started, starting) = blocking::channel();
        std::thread::Builder::new()
            .name("strims-node".to_owned())
            .stack_size(STACK_BYTES)
            .spawn(move || run(config, inbox, started))
            .map_err(|e| NodeError::Start(e.to_string()))?;
        match starting.recv() {
            Ok(Ok(())) => Ok(Arc::new(Node { commands })),
            Ok(Err(e)) => Err(NodeError::Start(e)),
            Err(blocking::RecvError) => Err(NodeError::Stopped),
        }
    }

    /// Connects to the frontend RPC.
    pub fn connect(&self) -> Result<Arc<NodeConnection>, NodeError> {
        let (input, node_input) = mpsc::unbounded_channel();
        let (node_output, output) = mpsc::channel(MAX_QUEUED_CALLS);
        let queued = Arc::new(AtomicUsize::new(0));
        let end = NodeEnd {
            input: node_input,
            queued: queued.clone(),
            output: node_output,
        };
        self.commands
            .send(Command::Connect(end))
            .map_err(|_| NodeError::Stopped)?;
        Ok(Arc::new(NodeConnection {
            input,
            queued,
            output: Mutex::new(output),
        }))
    }

    /// Holds a profile's upload to `bytes_per_second` at most, whatever its
    /// settings allow; none leaves it to them. A new node starts at none.
    pub fn set_max_upload(&self, bytes_per_second: Option<u64>) -> Result<(), NodeError> {
        self.commands
            .send(Command::SetMaxUpload(bytes_per_second))
            .map_err(|_| NodeError::Stopped)
    }

    /// Stops the node and ends its connections. Blocks until the store may
    /// be opened again.
    pub fn stop(&self) {
        let (stopped, stopping) = blocking::channel();
        if self.commands.send(Command::Stop(stopped)).is_ok() {
            // It errs when the node drops its sender.
            let _ = stopping.recv();
        }
    }
}

/// A connection to a node's frontend RPC. Dropping it closes it.
#[derive(uniffi::Object)]
pub struct NodeConnection {
    input: mpsc::UnboundedSender<Vec<u8>>,
    /// The bytes in `input`. Bound: [`MAX_QUEUED_BYTES`].
    queued: Arc<AtomicUsize>,
    output: Mutex<mpsc::Receiver<Vec<u8>>>,
}

#[uniffi::export]
impl NodeConnection {
    /// Sends length-prefixed Calls, split anywhere. Never blocks.
    pub fn send(&self, bytes: Vec<u8>) -> Result<(), NodeError> {
        let len = bytes.len();
        if self.queued.fetch_add(len, Ordering::Relaxed) + len > MAX_QUEUED_BYTES {
            self.queued.fetch_sub(len, Ordering::Relaxed);
            return Err(NodeError::Overflow);
        }
        self.input.send(bytes).map_err(|_| NodeError::Closed)
    }

    /// The next length-prefixed Call; none once the connection has ended.
    pub async fn receive(&self) -> Option<Vec<u8>> {
        self.output.lock().await.recv().await
    }
}

/// The service of a node in the app's process.
fn config(store: String, device: String, insecure_links: bool) -> Config {
    let mut config = Config {
        servers: vec![ServerConfig::new("127.0.0.1:0", [Service::Hls])],
        db: Db::File(store.into()),
        device: (!device.is_empty()).then_some(device),
        ..Config::default()
    };
    config.app.allow_insecure_ws = insecure_links;
    config.app.video.hls.local = true;
    config.app.webrtc.enabled = true;
    config.app.webrtc.listen = vec!["127.0.0.1:0".to_owned()];
    config
}

/// The node's thread: says in `started` how the start went, then runs until
/// told to stop or the [`Node`] drops.
fn run(
    config: Config,
    mut inbox: mpsc::UnboundedReceiver<Command>,
    started: blocking::Sender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = started.send(Err(e.to_string()));
            return;
        }
    };
    let tasks = LocalSet::new();
    let stopped = runtime.block_on(tasks.run_until(async {
        let svc = match Svc::start(config).await {
            Ok(svc) => svc,
            Err(e) => {
                let _ = started.send(Err(e.to_string()));
                return None;
            }
        };
        let _ = started.send(Ok(()));
        let stopped = loop {
            match inbox.recv().await {
                Some(Command::Connect(end)) => serve(&svc, end),
                Some(Command::SetMaxUpload(max)) => svc.set_max_upload(max),
                Some(Command::Stop(stopped)) => break Some(stopped),
                None => break None,
            }
        };
        svc.stop().await;
        stopped
    }));
    // The tasks hold the store.
    drop(tasks);
    drop(runtime);
    drop(inbox);
    drop(stopped);
}

/// Serves the frontend RPC at `end` until the app's end drops.
fn serve(svc: &Svc, end: NodeEnd) {
    let NodeEnd {
        input,
        queued,
        output,
    } = end;
    let reader = stream::unfold((input, queued), |(mut input, queued)| async move {
        let bytes = input.recv().await?;
        queued.fetch_sub(bytes.len(), Ordering::Relaxed);
        Some((Ok::<_, NodeError>(bytes), (input, queued)))
    });
    let writer = sink::unfold(output, |output, call: Vec<u8>| async move {
        output.send(call).await.map_err(|_| NodeError::Closed)?;
        Ok(output)
    });
    let connection = svc.connect_over(reader.boxed_local(), Box::pin(writer));
    spawn_local(async move {
        let res = connection.await;
        tracing::debug!(?res, "the app disconnected");
    });
}
