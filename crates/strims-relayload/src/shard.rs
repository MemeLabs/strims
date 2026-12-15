// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The load generator's viewers, sharded across threads: each thread runs
//! its viewers on a current-thread runtime in a `LocalSet`, as a node
//! runs, and answers the coordinator's commands.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::thread::JoinHandle;
use std::time::Duration as StdDuration;

use strims_node::{Clock, SystemClock};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{AbortHandle, LocalSet, spawn_local};

use crate::ramp::Read;
use crate::viewer::{self, Phase, Progress, Target, ViewerConfig};

/// What a viewer has done since the last drain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerReport {
    pub viewer: usize,
    /// The profile stream it watches.
    pub stream: usize,
    pub phase: Phase,
    /// Unit records read since the last drain.
    pub reads: Vec<Read>,
    /// The stream's record bytes it has read, in all.
    pub read_bytes: u64,
    /// Its swarm's DATA and INTEGRITY bytes written to its peers, in all.
    pub served_bytes: u64,
    /// When it joined the network, in ms from the run's start.
    pub joined_ms: Option<i64>,
    /// When it read its first unit, in ms from the run's start.
    pub first_read_ms: Option<i64>,
}

enum Command {
    Spawn {
        viewer: usize,
        stream: usize,
        target: Target,
        at_ms: i64,
    },
    Drain(oneshot::Sender<Vec<ViewerReport>>),
    Stop(oneshot::Sender<()>),
}

/// The viewer threads.
pub struct Shards {
    origin_ms: i64,
    commands: Vec<mpsc::UnboundedSender<Command>>,
    threads: Vec<JoinHandle<()>>,
}

impl Shards {
    /// Starts `threads` threads (at least 1) for viewers of `config`.
    pub fn start(threads: usize, config: ViewerConfig) -> Result<Shards, String> {
        let origin_ms = config.origin_ms;
        let mut commands = Vec::new();
        let mut handles = Vec::new();
        for i in 0..threads.max(1) {
            let (tx, rx) = mpsc::unbounded_channel();
            let config = config.clone();
            let handle = std::thread::Builder::new()
                .name(format!("viewers-{i}"))
                .spawn(move || shard(config, rx))
                .map_err(|e| format!("starting viewer thread {i}: {e}"))?;
            commands.push(tx);
            handles.push(handle);
        }
        Ok(Shards {
            origin_ms,
            commands,
            threads: handles,
        })
    }

    /// The run's start, in Unix ms, that join times count from.
    pub fn origin_ms(&self) -> i64 {
        self.origin_ms
    }

    /// Starts `viewer` watching profile stream `stream` at `target`, joining
    /// at `at_ms` from the run's start, on thread `viewer` mod the count.
    pub fn spawn(&self, viewer: usize, stream: usize, target: Target, at_ms: i64) {
        if let Some(tx) = self.commands.get(viewer % self.commands.len()) {
            let _ = tx.send(Command::Spawn {
                viewer,
                stream,
                target,
                at_ms,
            });
        }
    }

    /// Every viewer's report since the last drain, by viewer.
    pub async fn drain(&self) -> Vec<ViewerReport> {
        let mut waits = Vec::new();
        for tx in &self.commands {
            let (reply, wait) = oneshot::channel();
            if tx.send(Command::Drain(reply)).is_ok() {
                waits.push(wait);
            }
        }
        let mut out = Vec::new();
        for w in waits {
            out.extend(w.await.unwrap_or_default());
        }
        out.sort_by_key(|r| r.viewer);
        out
    }

    /// Stops every viewer and ends the threads.
    pub async fn stop(self) {
        let mut waits = Vec::new();
        for tx in &self.commands {
            let (reply, wait) = oneshot::channel();
            if tx.send(Command::Stop(reply)).is_ok() {
                waits.push(wait);
            }
        }
        for w in waits {
            let _ = w.await;
        }
        drop(self.commands);
        for t in self.threads {
            let _ = t.join();
        }
    }
}

struct Running {
    stream: usize,
    progress: Rc<RefCell<Progress>>,
    task: AbortHandle,
}

/// A viewer thread's loop: its viewers and the coordinator's commands.
fn shard(config: ViewerConfig, mut rx: mpsc::UnboundedReceiver<Command>) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(LocalSet::new().run_until(async move {
        let mut viewers: BTreeMap<usize, Running> = BTreeMap::new();
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Command::Spawn {
                    viewer,
                    stream,
                    target,
                    at_ms,
                } => {
                    let progress = Rc::new(RefCell::new(Progress::default()));
                    let config = config.clone();
                    let p = progress.clone();
                    let task = spawn_local(async move {
                        let wait = config.origin_ms + at_ms - SystemClock.now().unix_millis();
                        if let Ok(ms) = u64::try_from(wait) {
                            tokio::time::sleep(StdDuration::from_millis(ms)).await;
                        }
                        viewer::run(config, viewer as u64, target, p).await;
                    });
                    viewers.insert(
                        viewer,
                        Running {
                            stream,
                            progress,
                            task: task.abort_handle(),
                        },
                    );
                }
                Command::Drain(reply) => {
                    let reports = viewers
                        .iter()
                        .map(|(&viewer, r)| {
                            let mut p = r.progress.borrow_mut();
                            ViewerReport {
                                viewer,
                                stream: r.stream,
                                phase: p.phase.clone(),
                                reads: std::mem::take(&mut p.reads),
                                read_bytes: p.read_bytes,
                                served_bytes: p.served_bytes,
                                joined_ms: p.joined_ms,
                                first_read_ms: p.first_read_ms,
                            }
                        })
                        .collect();
                    let _ = reply.send(reports);
                }
                Command::Stop(reply) => {
                    for r in viewers.values() {
                        r.task.abort();
                    }
                    viewers.clear();
                    // The aborted tasks drop on the executor's next turn.
                    tokio::task::yield_now().await;
                    let _ = reply.send(());
                    return;
                }
            }
        }
    }));
}
