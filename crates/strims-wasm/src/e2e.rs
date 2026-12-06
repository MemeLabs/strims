// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A bare node for the browser link tests and the testbed's browser
//! nodes, driven over the frontend port.
//!
//! The e2e page (`src/web/e2e.ts`) starts its workers with `options.e2e`
//! set, and relays each worker's frontend port to a WebSocket of the
//! native harness, one binary WebSocket message per port message.
//! [`start`] runs the control task on that port: the harness starts a
//! node, has it dial, link and send, and hears about its peers and
//! messages. A testbed harness (strims-testbed's `testbed_browser`) also
//! has it run the testbed's swarm ([`strims_testbed::node`]), and the
//! page's player plays a media stream the node reads, fed on the worker's
//! feeds port (see below).
//!
//! # Protocol
//!
//! Each message is one JSON object, UTF-8 encoded, with a `type`. Byte
//! strings are lowercase hex; host ids are the id's 32 bytes in hex.
//! Numbers are integers of at most 2^53.
//!
//! Commands, from the harness:
//!
//! | `type` | fields | what the node does |
//! |---|---|---|
//! | `start` | `profileKey: {type, private, public}`, `rngSeed`, `networkKey`, `bindPort`, `echoPort`, `replyPort`, and optionally `maxBufferedAmount`, `statsBins: {originMs, widthMs}`, `parentLog`, `parentChecks`, `forecastLog`, `requestLog`, `timerLog`, `linkLog`, `controller` and `capture: {maxFileBytes, tap, label}` | Starts a node of [`node::browser_config`] with `ws://` dials allowed and no ICE servers (host candidates only), and `WebRtcConfig::max_buffered_amount` when given. `statsBins` keeps its stats bins (`NodeConfig::stats_bins`) of `widthMs` from `originMs` (Unix ms), `parentLog` its parent log (`NodeConfig::parent_log`), `parentChecks` its parent checks (`NodeConfig::decision_log`'s `ParentChoice`s, which take the tap `capture` would: not both), and `forecastLog` and `requestLog` (booleans) its scheduler's forecast log and its request and seed logs (`NodeConfig::forecast_log`, `request_log`), and `timerLog` (a boolean) its timers as they fire, read by the worker's `performance` clock (`NodeConfig::timer_log`, strims-testbed's `TimerLog`: the node task's, the host pacer's, the testbed line's and its frame writer's), and `linkLog` (a boolean) its links' I/O as it happens, read by that clock (`NodeConfig::link_log`, strims-testbed's `LinkLog`: the node task's hand-offs and takes, its links' writes, reads and messages, and its data channels' readings and `bufferedamountlow` events), for the testbed's records. `controller` names its swarm controller in ppspp's registry (`NodeConfig::swarm_controller`; `legacy` without it), and a name the registry lacks fails the command. With `capture`, the node captures its ppspp traffic (`NodeConfig::ppspp_capture`, labelled `label`) and sends the dump's bytes (see below). It joins the network `networkKey` with `NetworkOptions::auto_bind_port` `bindPort`, handles vpn messages on `echoPort` and `replyPort`, and reports `started`. Only the first `start` runs. |
//! | `dial` | `uri` | Dials `uri` and reports `dialed`. |
//! | `connectPeer` | `hostId` | Starts a peer exchange with the host on the network (`Node::connect_peer`) and reports `connecting`. |
//! | `send` | `hostId`, `bytes` | Sends `bytes` from `replyPort` to the host's `echoPort`. Nothing is reported unless it fails. |
//! | `stats` | | Reports `stats`. |
//! | `testbed` | `index`, `nodes`, `startMs`, `secs`, `arrives`, and optionally `rate`, `chunk` with `munro`, `units` and `timerProbe` | Runs the testbed's swarm as node `index` of `nodes` ([`strims_testbed::node::run`]), negotiating it with every peer linked since `start` through the transfers' announce and answer as a deployed node does, but without the network membership run that precedes them on a deployed node ([`strims_testbed::peers`]), and sends its line each second (see below). A viewer that `arrives` (a boolean) reads from the live edge ([`Settings::arrives`]): the harness makes its links into the running stream. With `units`, the stream is media in the unit format in a swarm of `units` chunks per signature ([`strims_testbed::media`]), which the node reads as a viewer and feeds the page's player (see below). With `timerProbe` (a boolean) and `start`'s `timerLog`, it runs the timer probe too ([`strims_testbed::node::probe`]). Only the first `testbed` runs. |
//!
//! Events, from the node:
//!
//! | `type` | fields | when |
//! |---|---|---|
//! | `started` | `hostId`, `controller` | The node runs, its swarm controller the one `controller` names in ppspp's registry. |
//! | `dialed` | `uri`, `hostId` | A dial linked to `hostId`. |
//! | `connecting` | `hostId`, `started`, `atMs` | A `connectPeer` returned; `started` is false when the host is this node, already a peer, or being exchanged with. `atMs` is when the command came (Unix ms). |
//! | `peerAdded` | `hostId`, `kind` (`tcp`, `ws`, `webrtc` or `other`), `dialed` | A link finished its handshake; `dialed` is set when this node dialed or offered it. |
//! | `peerRemoved` | `hostId` | A peer went away. |
//! | `exchangeClosed` | `hostId`, `outcome` | A peer exchange ended; `outcome` is the `ExchangeOutcome`'s debug form. |
//! | `message` | `from`, `bytes` | A vpn message arrived on `replyPort`. |
//! | `stats` | `echoed`, `echoErrors`, `eventsDropped`, `linkQueueFull`, `deliveriesDropped`, `links: [{kind, mtu, readBytes, writeBytes}]` | Answers `stats`. |
//! | `error` | `command`, `message`, and a failed dial's `uri` or `connectPeer`'s `hostId` | A command didn't parse or failed, an echo failed (`command` `echo`), or the testbed reported something (`command` `testbed`). |
//! | `captureOpen` | `file`, `node` | The capture started file `file` of the node named `node`. |
//!
//! A capture's bytes come as binary messages that aren't JSON: `0x01`,
//! then the file's index as a LEB128 varint, then the bytes that follow
//! in that file. The node sends them each time the capture flushes, which
//! is between records, about once a second.
//!
//! The testbed's line of a second comes as one too: `0x03`, then
//! `Date.now()` as it's posted (a big-endian u64 of ms), then the line,
//! UTF-8, with `cpu_ms` `null`.
//!
//! # The lines worker
//!
//! The node's worker only takes each line's parts
//! ([`strims_testbed::node::LineParts`]); the page's lines worker writes
//! the line ([`start_lines`]), so its writing takes none of the node's
//! thread. A testbed's page (`e2e.html?lines=1`) starts it, and creates
//! a channel between the two: the node posts
//! each line's parts on its end (`start`'s `lines`) as one transferred
//! buffer of their bytes ([`strims_testbed::record::wire`]), and the
//! lines worker posts each line, as the binary message above, on `out`,
//! which the page relays to the harness as a message of the node's; a
//! lines worker that dies the page reports as an `error` of `command`
//! `lines`. Without a lines port the node writes its lines itself.
//!
//! # A media stream's feed
//!
//! When the node starts reading a media stream as a viewer, it sends the
//! page the binary message `0x02` alone, which the page doesn't relay: the
//! page then opens a feed for its player on the worker's feeds port, as
//! an app page does (`src/web/wasm.ts`'s `FeedHost`). The node feeds the
//! stream to each feed's port as [`crate::feed`] feeds an app's player:
//! batches of the stream's pieces within the port's window, the reader
//! waiting while the window is full, and an end batch when the stream
//! ends. The feeds port takes
//!
//! - `{type: "open", id, port}` (a request's other fields are ignored):
//!   the port takes the stream over from the feed before it, from the next
//!   whole record after a discontinuity
//!   ([`Viewer::resync`](strims_testbed::media::Viewer::resync)). A
//!   restarted player starts there; it doesn't rewind to its GOP's start.
//! - `{type: "close", id}`: the feed closes, and the stream waits for
//!   another.
//!
//! The node posts `{type: "closed", id, message}` on the feeds port when
//! the stream ends, or a feed's port closes.
//!
//! Every vpn message on `echoPort` goes back to its sender's port,
//! unchanged and from `echoPort`, in the order the messages arrived; it
//! isn't reported. Commands run in the order they arrive, and each runs
//! to completion before the next, except `dial` and `connectPeer`, which
//! report when they finish, and `testbed`, which runs on.
//!
//! The testbed measures lag and its timers' lateness on `Date.now()`, read
//! at the moment: [`clock::now`] holds the time a turn of the event loop
//! started.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;

use futures_util::future::{Either, select};

use js_sys::{Array, ArrayBuffer, JSON, Object, Reflect, Uint8Array};
use strims_base::time::Time;
use strims_node_core::{
    HostId, NetworkId, NetworkOptions, Node, NodeEvent, NodeEvents, PpsppCapture, StatsBins,
    SwarmControllerKind,
};
use strims_proto::types::Key;
use strims_testbed::media::Viewer;
use strims_testbed::node::{LineParts, LineWriter, Runtime, Settings, Stream, kind_name};
use strims_testbed::peers::{self, Peers};
use strims_testbed::record::links::LinkLog;
use strims_testbed::record::wire::Wire;
use strims_testbed::record::{DecisionLog, ParentLog, TimerContext, TimerLog};
use strims_testbed::shape::RATE;
use strims_transfer::SwarmRead;
use strims_video::{EgressPiece, VideoError};
use tokio::sync::mpsc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{MessageEvent, MessagePort};

use crate::clock::WasmClock;
use crate::factory::WasmSpawn;
use crate::feed::{FeedPort, Pieces, Stopped, pump};
use crate::{clock, js, node, runtime};

/// Whether `options` asks for the e2e node: `options.e2e` is `true`.
pub fn requested(options: &JsValue) -> bool {
    property(options, "e2e").as_bool() == Some(true)
}

/// Runs the control task on `frontend` (see the [module docs](self)). The
/// node it starts signals WebRTC with the window over `signal`, feeds the
/// page's player on `feeds`, and hands its testbed lines' parts to the
/// lines worker on `lines`.
pub fn start(
    frontend: MessagePort,
    signal: MessagePort,
    feeds: Option<MessagePort>,
    lines: Option<MessagePort>,
) {
    let (commands_tx, commands) = mpsc::unbounded_channel();
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        // Anything but an ArrayBuffer is no bytes, which don't parse.
        let bytes = match e.data().dyn_into::<ArrayBuffer>() {
            Ok(b) => Uint8Array::new(&b).to_vec(),
            Err(_) => Vec::new(),
        };
        let _ = commands_tx.send(bytes);
    });
    // Setting `onmessage` starts the port, which delivers what it buffered.
    frontend.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    let control = Control {
        out: Out(frontend),
        signal: Some(signal),
        running: None,
        events: None,
        feeds: feeds.map(Feeds::serve),
        lines: lines.map(Out),
        _on_message: on_message,
    };
    // Detached: the worker runs it for as long as it lives.
    drop(runtime::spawn(control.run(commands)));
}

/// The harness's end of the frontend port.
#[derive(Clone)]
struct Out(MessagePort);

impl Out {
    /// Posts `fields` as one JSON message.
    fn post(&self, fields: &[(&str, JsValue)]) {
        let o = Object::new();
        for (k, v) in fields {
            let _ = Reflect::set(&o, &JsValue::from_str(k), v);
        }
        let text = match JSON::stringify(&o) {
            Ok(t) => String::from(t),
            Err(e) => {
                tracing::warn!(error = %js::describe(&e), "e2e: unencodable event");
                return;
            }
        };
        let buffer = Uint8Array::from(text.as_bytes()).buffer();
        if let Err(e) = self
            .0
            .post_message_with_transferable(&buffer, &Array::of1(&buffer))
        {
            tracing::warn!(error = %js::describe(&e), "e2e: frontend port");
        }
    }

    /// Posts `bytes` as one binary message.
    fn post_bytes(&self, bytes: &[u8]) {
        self.post_parts(&[bytes]);
    }

    /// Posts `parts` as one binary message, each copied once, out of the
    /// worker's memory into the message's buffer.
    fn post_parts(&self, parts: &[&[u8]]) {
        let len = parts.iter().map(|p| p.len()).sum::<usize>();
        let Ok(len) = u32::try_from(len) else {
            tracing::warn!(len, "e2e: a message too long to post");
            return;
        };
        let bytes = Uint8Array::new_with_length(len);
        let mut at = 0;
        for p in parts {
            // Each part fits: the parts' lengths sum to `len`.
            let end = at + p.len() as u32;
            bytes.subarray(at, end).copy_from(p);
            at = end;
        }
        let buffer = bytes.buffer();
        if let Err(e) = self
            .0
            .post_message_with_transferable(&buffer, &Array::of1(&buffer))
        {
            tracing::warn!(error = %js::describe(&e), "e2e: frontend port");
        }
    }

    fn error(&self, command: &str, message: &str) {
        self.post(&[
            ("type", "error".into()),
            ("command", command.into()),
            ("message", message.into()),
        ]);
    }
}

/// The started node and what its commands and echoes need.
#[derive(Clone)]
struct Running {
    node: Node,
    net: NetworkId,
    echo_port: u16,
    reply_port: u16,
    counts: Rc<Counts>,
    /// With `start`'s `parentLog`, the node's parent log.
    parents: Option<ParentLog>,
    /// With `start`'s `parentChecks`, the node's parent checks.
    checks: Option<DecisionLog>,
    /// With `start`'s `timerLog`, the node's timer log.
    timers: Option<TimerLog>,
    /// With `start`'s `linkLog`, the node's link log.
    links: Option<LinkLog>,
}

#[derive(Default)]
struct Counts {
    echoed: Cell<u64>,
    echo_errors: Cell<u64>,
}

struct Control {
    out: Out,
    /// Until `start` hands it to the node.
    signal: Option<MessagePort>,
    running: Option<Running>,
    /// The node's events since `start` that its testbed's peers take
    /// ([`peers::serves`]), until `testbed` takes them.
    events: Option<mpsc::UnboundedReceiver<NodeEvent>>,
    /// The feeds port, which feeds the page's player.
    feeds: Option<Rc<Feeds>>,
    /// The port to the lines worker.
    lines: Option<Out>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
}

impl Control {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Vec<u8>>) {
        while let Some(bytes) = commands.recv().await {
            let cmd = match parse(&bytes) {
                Ok(c) => c,
                Err(e) => {
                    self.out.error("", &e);
                    continue;
                }
            };
            let kind = property(&cmd, "type").as_string().unwrap_or_default();
            if let Err(e) = self.command(&kind, &cmd).await {
                self.out.error(&kind, &e);
            }
        }
    }

    async fn command(&mut self, kind: &str, cmd: &JsValue) -> Result<(), String> {
        if kind == "start" {
            return self.start(cmd).await;
        }
        let r = self.running.clone().ok_or("the node isn't started")?;
        match kind {
            "dial" => {
                let uri = string(cmd, "uri")?;
                let out = self.out.clone();
                // Detached: the dial timeout bounds it.
                drop(runtime::spawn(async move {
                    match r.node.dial(&uri).await {
                        Ok(host) => out.post(&[
                            ("type", "dialed".into()),
                            ("uri", uri.as_str().into()),
                            ("hostId", host_id(host)),
                        ]),
                        Err(e) => out.post(&[
                            ("type", "error".into()),
                            ("command", "dial".into()),
                            ("uri", uri.as_str().into()),
                            ("message", e.to_string().as_str().into()),
                        ]),
                    }
                }));
            }
            "connectPeer" => {
                let at = js_sys::Date::now();
                let host = host(cmd, "hostId")?;
                let out = self.out.clone();
                drop(runtime::spawn(async move {
                    match r.node.connect_peer(r.net, host).await {
                        Ok(started) => out.post(&[
                            ("type", "connecting".into()),
                            ("hostId", host_id(host)),
                            ("started", started.into()),
                            ("atMs", at.into()),
                        ]),
                        Err(e) => out.post(&[
                            ("type", "error".into()),
                            ("command", "connectPeer".into()),
                            ("hostId", host_id(host)),
                            ("message", e.to_string().as_str().into()),
                        ]),
                    }
                }));
            }
            "send" => {
                let host = host(cmd, "hostId")?;
                let body = bytes(cmd, "bytes")?;
                r.node
                    .send(r.net, host, r.echo_port, r.reply_port, body)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            "stats" => {
                let m = r.node.metrics().await.map_err(|e| e.to_string())?;
                let links: Array = m
                    .links
                    .iter()
                    .map(|l| {
                        let o = Object::new();
                        let set = |k: &str, v: JsValue| {
                            let _ = Reflect::set(&o, &JsValue::from_str(k), &v);
                        };
                        set("kind", kind_name(l.kind).into());
                        set("mtu", number(l.mtu as u64));
                        set("readBytes", number(l.metrics.read_bytes));
                        set("writeBytes", number(l.metrics.write_bytes));
                        JsValue::from(o)
                    })
                    .collect();
                self.out.post(&[
                    ("type", "stats".into()),
                    ("echoed", number(r.counts.echoed.get())),
                    ("echoErrors", number(r.counts.echo_errors.get())),
                    ("eventsDropped", number(m.driver.events_dropped)),
                    ("linkQueueFull", number(m.vpn.link_queue_full)),
                    ("deliveriesDropped", number(m.vpn.deliveries_dropped)),
                    ("links", links.into()),
                ]);
            }
            "testbed" => {
                let events = self.events.take().ok_or("the testbed already runs")?;
                let rate = match property(cmd, "rate") {
                    v if v.is_undefined() => RATE,
                    _ => int(cmd, "rate")?,
                };
                let size = |key: &str| usize::try_from(int(cmd, key)?).map_err(|e| e.to_string());
                let chunks = match property(cmd, "chunk") {
                    v if v.is_undefined() => None,
                    _ => Some((size("chunk")?, size("munro")?)),
                };
                let stream = match property(cmd, "units") {
                    v if v.is_undefined() => Stream::Frames,
                    _ => Stream::Units {
                        chunks_per_signature: size("units")?,
                    },
                };
                let arrives = property(cmd, "arrives")
                    .as_bool()
                    .ok_or("arrives: not a boolean")?;
                let settings = Settings {
                    index: size("index")?,
                    nodes: size("nodes")?,
                    start_ms: int(cmd, "startMs")?,
                    secs: int(cmd, "secs")?,
                    arrives,
                    rate,
                    chunks,
                    stream,
                    probe: property(cmd, "timerProbe").as_bool().unwrap_or(false),
                };
                let out = self.out.clone();
                let feeds = self.feeds.clone();
                let lines = self.lines.clone();
                // Detached: it ends 5 s after the stream does.
                drop(runtime::spawn(async move {
                    let rt = Testbed {
                        out: out.clone(),
                        feeds,
                        lines,
                        writer: Rc::default(),
                        last: Rc::default(),
                    };
                    let peers = Peers::new(&r.node, events, WasmClock, WasmSpawn);
                    if let Err(e) = strims_testbed::node::run(
                        &r.node,
                        peers,
                        settings,
                        None,
                        strims_testbed::node::NodeLogs {
                            parents: r.parents.as_ref(),
                            checks: r.checks.as_ref(),
                            timers: r.timers.as_ref(),
                            links: r.links.as_ref(),
                        },
                        &rt,
                    )
                    .await
                    {
                        out.error("testbed", &e);
                    }
                }));
            }
            _ => return Err("unknown command".to_owned()),
        }
        Ok(())
    }

    async fn start(&mut self, cmd: &JsValue) -> Result<(), String> {
        let key = property(cmd, "profileKey");
        let profile_key = Key {
            r#type: i32::try_from(int(&key, "type")?).map_err(|e| e.to_string())?,
            private: bytes(&key, "private")?,
            public: bytes(&key, "public")?,
        };
        let rng_seed = int(cmd, "rngSeed")?;
        let network_key = bytes(cmd, "networkKey")?;
        let bind_port = port(cmd, "bindPort")?;
        let echo_port = port(cmd, "echoPort")?;
        let reply_port = port(cmd, "replyPort")?;
        let max_buffered = match property(cmd, "maxBufferedAmount") {
            v if v.is_undefined() => None,
            _ => Some(usize::try_from(int(cmd, "maxBufferedAmount")?).map_err(|e| e.to_string())?),
        };
        let stats_bins = match property(cmd, "statsBins") {
            b if b.is_undefined() || b.is_null() => None,
            b => Some(StatsBins {
                origin: Time::from_unix_millis(
                    i64::try_from(int(&b, "originMs")?).map_err(|e| e.to_string())?,
                ),
                width: strims_base::time::Duration::from_millis(
                    i64::try_from(int(&b, "widthMs")?).map_err(|e| e.to_string())?,
                ),
            }),
        };
        let parents = property(cmd, "parentLog")
            .as_bool()
            .unwrap_or(false)
            .then(ParentLog::default);
        let checks = property(cmd, "parentChecks")
            .as_bool()
            .unwrap_or(false)
            .then(DecisionLog::default);
        let forecast_log = property(cmd, "forecastLog").as_bool().unwrap_or(false);
        let timers = property(cmd, "timerLog")
            .as_bool()
            .unwrap_or(false)
            .then(|| TimerLog::new(TimerContext::Worker));
        let links = property(cmd, "linkLog")
            .as_bool()
            .unwrap_or(false)
            .then(|| LinkLog::new(Arc::new(clock::precise_now)));
        let request_log = property(cmd, "requestLog").as_bool().unwrap_or(false);
        let controller = match property(cmd, "controller") {
            c if c.is_undefined() || c.is_null() => SwarmControllerKind::default(),
            c => c
                .as_string()
                .ok_or("controller: not a string")?
                .parse::<SwarmControllerKind>()
                .map_err(|e| format!("controller: {e}"))?,
        };
        let capture = match property(cmd, "capture") {
            c if c.is_undefined() || c.is_null() => None,
            c => Some((
                int(&c, "maxFileBytes")?,
                property(&c, "tap").as_bool().unwrap_or(true),
                property(&c, "label").as_string().unwrap_or_default(),
            )),
        };
        let signal = self.signal.take().ok_or("already started")?;

        let mut config = node::browser_config(profile_key, rng_seed);
        config.allow_insecure_ws = true;
        config.webrtc.endpoint.ice_servers = Some(Vec::new());
        if let Some(m) = max_buffered {
            config.webrtc.max_buffered_amount = m;
        }
        if let Some((max_file_bytes, tap, label)) = capture {
            let (chunks, rx) = mpsc::unbounded_channel();
            config.label = label;
            config.ppspp_capture = Some(PpsppCapture {
                open: Arc::new(move |node: &[u8], file| {
                    let _ = chunks.send(Chunk::Open {
                        node: node.to_vec(),
                        file,
                    });
                    Ok(Box::new(ChunkWriter {
                        chunks: chunks.clone(),
                        file,
                        buf: Vec::new(),
                    }) as Box<dyn io::Write + Send>)
                }),
                max_file_bytes,
                tap,
                meter: false,
            });
            drop(runtime::spawn(post_capture(self.out.clone(), rx)));
        }
        config.stats_bins = stats_bins;
        config.parent_log = parents.as_ref().map(ParentLog::sink);
        config.decision_log = checks.as_ref().map(DecisionLog::sink);
        config.forecast_log = forecast_log;
        config.request_log = request_log;
        config.swarm_controller = controller;
        config.timer_log = timers.as_ref().map(TimerLog::sink);
        config.link_log = links.as_ref().map(LinkLog::sink);
        let (node, events) = node::spawn(config, signal).map_err(|e| e.to_string())?;
        let options = NetworkOptions {
            auto_bind_port: Some(bind_port),
        };
        let net = node
            .add_network(&network_key, options)
            .await
            .map_err(|e| e.to_string())?;
        for p in [echo_port, reply_port] {
            node.set_vpn_handler(net, p)
                .await
                .map_err(|e| e.to_string())?;
        }
        let running = Running {
            node,
            net,
            echo_port,
            reply_port,
            counts: Rc::default(),
            parents,
            checks,
            timers,
            links,
        };
        let (events_tx, testbed_events) = mpsc::unbounded_channel();
        self.events = Some(testbed_events);
        // It runs once this task waits: after `started` is posted.
        drop(runtime::spawn(watch(
            running.clone(),
            events,
            self.out.clone(),
            events_tx,
        )));
        let id = running.node.host_id();
        tracing::info!(host_id = %id, "e2e node started");
        self.out.post(&[
            ("type", "started".into()),
            ("hostId", host_id(id)),
            ("controller", controller.name().into()),
        ]);
        self.running = Some(running);
        Ok(())
    }
}

/// What the capture's files send the harness.
enum Chunk {
    Open { node: Vec<u8>, file: u64 },
    Bytes { file: u64, bytes: Vec<u8> },
}

/// A capture file whose bytes go to the harness at each flush, so each
/// message ends on a record.
struct ChunkWriter {
    chunks: mpsc::UnboundedSender<Chunk>,
    file: u64,
    buf: Vec<u8>,
}

impl io::Write for ChunkWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.buf);
        self.chunks
            .send(Chunk::Bytes {
                file: self.file,
                bytes,
            })
            .map_err(|_| io::Error::other("the control task ended"))
    }
}

impl Drop for ChunkWriter {
    fn drop(&mut self) {
        let _ = io::Write::flush(self);
    }
}

/// Posts the capture's files to the harness as they come.
async fn post_capture(out: Out, mut chunks: mpsc::UnboundedReceiver<Chunk>) {
    let mut msg = Vec::new();
    while let Some(c) = chunks.recv().await {
        match c {
            Chunk::Open { node, file } => out.post(&[
                ("type", "captureOpen".into()),
                ("file", number(file)),
                ("node", hex(&node).into()),
            ]),
            Chunk::Bytes { file, bytes } => {
                msg.clear();
                msg.push(CAPTURE_BYTES);
                let mut v = file;
                while v >= 0x80 {
                    msg.push(v as u8 | 0x80);
                    v >>= 7;
                }
                msg.push(v as u8);
                msg.extend_from_slice(&bytes);
                out.post_bytes(&msg);
            }
        }
    }
}

/// The first byte of a binary message of capture bytes; a JSON message's
/// is `{`.
pub const CAPTURE_BYTES: u8 = 0x01;
/// The binary message that has the page open a feed for its player.
pub const MEDIA_OPEN: u8 = 0x02;
/// The first byte of a binary message that carries the testbed's line.
pub const SAMPLE: u8 = 0x03;

/// Posts `line` on `out` as its binary message (see the
/// [module docs](self)), its bytes copied once into the message.
fn post_line(out: &Out, line: &str) {
    // `as` saturates, and NaN is 0.
    let post = js_sys::Date::now() as u64;
    let mut head = [SAMPLE; 9];
    for (h, b) in head.iter_mut().skip(1).zip(post.to_be_bytes()) {
        *h = b;
    }
    out.post_parts(&[&head, line.as_bytes()]);
}

/// Runs the lines worker (see the [module docs](self#the-lines-worker)):
/// each line's parts that arrive on `port` it writes into the line, in the
/// order they come, and posts on `out`. Bytes that aren't a line's parts
/// are dropped, with a warning.
pub fn start_lines(port: MessagePort, out: MessagePort) {
    let out = Out(out);
    let mut writer = LineWriter::default();
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        let Ok(buffer) = e.data().dyn_into::<ArrayBuffer>() else {
            tracing::warn!("e2e: a lines message that isn't bytes");
            return;
        };
        let bytes = Uint8Array::new(&buffer).to_vec();
        let mut r = bytes.as_slice();
        match LineParts::from_wire(&mut r) {
            Some(parts) if r.is_empty() => post_line(&out, &writer.write(parts)),
            _ => tracing::warn!("e2e: a lines message that isn't a line's parts"),
        }
    });
    // Setting `onmessage` starts the port, which delivers what it buffered.
    port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    // The worker serves the port for the rest of its life.
    on_message.forget();
}

/// Reports the node's events, hands those its testbed's peers take to
/// `testbed` ([`peers::serves`]), and echoes the messages on the echo
/// port, until the node stops.
async fn watch(
    r: Running,
    mut events: NodeEvents,
    out: Out,
    testbed: mpsc::UnboundedSender<NodeEvent>,
) {
    while let Some(e) = events.recv().await {
        if peers::serves(&e) {
            let _ = testbed.send(e.clone());
        }
        match e {
            NodeEvent::PeerAdded(p) => {
                out.post(&[
                    ("type", "peerAdded".into()),
                    ("hostId", host_id(p.host_id)),
                    ("kind", kind_name(p.kind).into()),
                    ("dialed", p.dialed.into()),
                ]);
            }
            NodeEvent::PeerRemoved { host_id: h } => {
                out.post(&[("type", "peerRemoved".into()), ("hostId", host_id(h))])
            }
            NodeEvent::ExchangeClosed {
                host_id: h,
                outcome,
                ..
            } => out.post(&[
                ("type", "exchangeClosed".into()),
                ("hostId", host_id(h)),
                ("outcome", format!("{outcome:?}").into()),
            ]),
            NodeEvent::Message(d) if d.dst_port == r.echo_port => {
                // Awaited before the next event, so echoes keep their order.
                match r
                    .node
                    .send(r.net, d.src, d.src_port, r.echo_port, d.body)
                    .await
                {
                    Ok(()) => r.counts.echoed.set(r.counts.echoed.get() + 1),
                    Err(e) => {
                        r.counts.echo_errors.set(r.counts.echo_errors.get() + 1);
                        out.error("echo", &e.to_string());
                    }
                }
            }
            NodeEvent::Message(d) if d.dst_port == r.reply_port => out.post(&[
                ("type", "message".into()),
                ("from", host_id(d.src)),
                ("bytes", hex(&d.body).into()),
            ]),
            _ => {}
        }
    }
}

/// What the page asks of its player's feeds.
enum FeedRequest {
    Open { id: u64, port: MessagePort },
    Close { id: u64 },
}

/// The feeds port: the page's requests, and the events the node posts it.
struct Feeds {
    port: MessagePort,
    /// The requests not yet taken, until the stream's player takes them.
    requests: RefCell<Option<mpsc::UnboundedReceiver<FeedRequest>>>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
}

impl Feeds {
    /// Takes the page's requests on `port`, which starts delivering them.
    fn serve(port: MessagePort) -> Rc<Feeds> {
        let (tx, rx) = mpsc::unbounded_channel();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            let msg = e.data();
            let id = int(&msg, "id");
            let request = match (property(&msg, "type").as_string().as_deref(), id) {
                (Some("open"), Ok(id)) => match property(&msg, "port").dyn_into::<MessagePort>() {
                    Ok(port) => FeedRequest::Open { id, port },
                    Err(_) => {
                        tracing::warn!("e2e: a feed open without a port");
                        return;
                    }
                },
                (Some("close"), Ok(id)) => FeedRequest::Close { id },
                _ => {
                    tracing::warn!("e2e: an unknown feeds message");
                    return;
                }
            };
            let _ = tx.send(request);
        });
        port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        Rc::new(Feeds {
            port,
            requests: RefCell::new(Some(rx)),
            _on_message: on_message,
        })
    }

    /// Posts `{type: "closed", id, message}` to the page.
    fn closed(&self, id: u64, message: &str) {
        let o = Object::new();
        let _ = Reflect::set(&o, &"type".into(), &"closed".into());
        let _ = Reflect::set(&o, &"id".into(), &number(id));
        let _ = Reflect::set(&o, &"message".into(), &message.into());
        if let Err(e) = self.port.post_message(&o) {
            tracing::warn!(error = %js::describe(&e), "e2e: feeds port");
        }
    }
}

/// The next request that changes which feed takes the stream: an open,
/// or the close of feed `current`. `None` once the feeds port is gone.
async fn next_request(
    requests: &mut mpsc::UnboundedReceiver<FeedRequest>,
    current: Option<u64>,
) -> Option<FeedRequest> {
    loop {
        match requests.recv().await? {
            FeedRequest::Close { id } if Some(id) != current => {}
            r => return Some(r),
        }
    }
}

/// A viewer's stream for [`pump`], counting the batches posted on `port`
/// and the bytes of records in the viewer's stats.
struct Fed<'v, 'a, S> {
    viewer: &'v mut Viewer<'a, S, Testbed>,
    port: &'v FeedPort,
    /// The batches posted on `port` counted so far.
    posted: u64,
}

impl<S: SwarmRead> Pieces for Fed<'_, '_, S> {
    fn next(&mut self, max: usize) -> impl Future<Output = Result<EgressPiece<'_>, VideoError>> {
        let stats = self.viewer.stats();
        let posted = self.port.posted();
        let batches = posted.saturating_sub(std::mem::replace(&mut self.posted, posted));
        let viewer = &mut *self.viewer;
        async move {
            let piece = viewer.next(max).await?;
            let bytes = match piece {
                EgressPiece::Data(d) => d.len(),
                _ => 0,
            };
            if batches > 0 || bytes > 0 {
                // `as` saturates, and NaN is 0.
                let now = js_sys::Date::now() as u64;
                stats.borrow_mut().sent(batches, bytes, now);
            }
            Ok(piece)
        }
    }
}

/// The testbed's side of the worker: its lines' parts go to the lines
/// worker, and a media stream to the page's player on its feeds.
#[derive(Clone)]
struct Testbed {
    out: Out,
    feeds: Option<Rc<Feeds>>,
    /// The port to the lines worker.
    lines: Option<Out>,
    /// Without one, what writes the lines here.
    writer: Rc<RefCell<LineWriter>>,
    /// The bytes of the last line's parts, which the next's start as large.
    last: Rc<Cell<usize>>,
}

impl Testbed {
    /// Feeds the viewer's stream to the feeds the page opens, each taking
    /// it over from the one before, until the stream ends (see the
    /// [module docs](self#a-media-streams-feed)).
    async fn feed<S: SwarmRead>(&self, mut viewer: Viewer<'_, S, Testbed>) -> Result<(), String> {
        let feeds = self.feeds.clone().ok_or("the page gave no feeds port")?;
        let mut requests = feeds
            .requests
            .borrow_mut()
            .take()
            .ok_or("the page's player is fed already")?;
        self.out.post_bytes(&[MEDIA_OPEN]);
        let mut current: Option<(u64, FeedPort)> = None;
        loop {
            let (id, port) = match current.take() {
                Some(c) => c,
                None => match next_request(&mut requests, None).await {
                    Some(FeedRequest::Open { id, port }) => (id, FeedPort::new(port)),
                    Some(FeedRequest::Close { .. }) => continue,
                    None => return Err("the feeds port closed".to_owned()),
                },
            };
            let fed = {
                let mut pieces = Fed {
                    viewer: &mut viewer,
                    port: &port,
                    posted: port.posted(),
                };
                let pumped = pin!(pump(&mut pieces, &port));
                let request = pin!(next_request(&mut requests, Some(id)));
                match select(pumped, request).await {
                    Either::Left((stopped, _)) => Ok(stopped),
                    Either::Right((request, _)) => Err(request),
                }
            };
            match fed {
                Ok(Stopped::Stream(VideoError::StreamClosed)) => {
                    port.end();
                    feeds.closed(id, &VideoError::StreamClosed.to_string());
                    return Ok(());
                }
                Ok(Stopped::Stream(e)) => {
                    // The stream reads on, into the same feed.
                    self.error(format!("read: {e}"));
                    current = Some((id, port));
                }
                Ok(Stopped::Port) => {
                    feeds.closed(id, &Stopped::Port.to_string());
                    viewer.resync();
                }
                Err(Some(FeedRequest::Open { id, port: next })) => {
                    drop(port);
                    viewer.resync();
                    current = Some((id, FeedPort::new(next)));
                }
                Err(Some(FeedRequest::Close { .. })) => viewer.resync(),
                Err(None) => return Err("the feeds port closed".to_owned()),
            }
        }
    }
}

impl Runtime for Testbed {
    fn now_ms(&self) -> u64 {
        // `as` saturates, and NaN is 0.
        js_sys::Date::now() as u64
    }

    fn precise_now(&self) -> Time {
        clock::precise_now()
    }

    async fn sleep_until_ms(&self, at_ms: u64) {
        clock::Sleep::until(Time::from_unix_millis(at_ms as i64)).await;
    }

    fn yield_now(&self) -> impl Future<Output = ()> {
        clock::yield_now()
    }

    fn cpu_ms(&self) -> Option<u64> {
        None
    }

    /// Posts the line's parts to the lines worker as their bytes, copied
    /// once out of the worker's memory (see the
    /// [module docs](self#the-lines-worker)), yielding between the two.
    async fn line(&self, parts: LineParts) {
        match &self.lines {
            Some(port) => {
                let mut bytes = Vec::with_capacity(self.last.get());
                parts.to_wire(&mut bytes);
                drop(parts);
                self.last.set(bytes.len());
                clock::yield_now().await;
                port.post_bytes(&bytes);
            }
            None => {
                let line = self.writer.borrow_mut().write(parts);
                post_line(&self.out, &line);
            }
        }
    }

    fn error(&self, message: String) {
        self.out.error("testbed", &message);
    }

    fn play<S: SwarmRead>(
        &self,
        viewer: Viewer<'_, S, Self>,
    ) -> impl Future<Output = Result<(), String>> {
        self.feed(viewer)
    }
}

fn host_id(id: HostId) -> JsValue {
    hex(&id.to_bytes()).into()
}

fn number(n: u64) -> JsValue {
    // Counters stay far below 2^53.
    JsValue::from_f64(n as f64)
}

fn parse(bytes: &[u8]) -> Result<JsValue, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let v = JSON::parse(text).map_err(|e| js::describe(&e))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err("not a JSON object".to_owned())
    }
}

fn property(v: &JsValue, key: &str) -> JsValue {
    if !v.is_object() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn string(v: &JsValue, key: &str) -> Result<String, String> {
    property(v, key)
        .as_string()
        .ok_or_else(|| format!("{key}: not a string"))
}

/// A non-negative integer of at most 2^53.
fn int(v: &JsValue, key: &str) -> Result<u64, String> {
    match property(v, key).as_f64() {
        Some(n) if n.fract() == 0.0 && (0.0..=9_007_199_254_740_992.0).contains(&n) => Ok(n as u64),
        _ => Err(format!("{key}: not an integer")),
    }
}

fn port(v: &JsValue, key: &str) -> Result<u16, String> {
    u16::try_from(int(v, key)?).map_err(|_| format!("{key}: not a port"))
}

fn bytes(v: &JsValue, key: &str) -> Result<Vec<u8>, String> {
    unhex(&string(v, key)?).ok_or_else(|| format!("{key}: not hex"))
}

fn host(v: &JsValue, key: &str) -> Result<HostId, String> {
    let b: [u8; 32] = bytes(v, key)?
        .try_into()
        .map_err(|_| format!("{key}: not 32 bytes"))?;
    Ok(HostId::from_bytes(&b))
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = s.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[hi, lo]| {
            let hi = char::from(hi).to_digit(16)?;
            let lo = char::from(lo).to_digit(16)?;
            u8::try_from(hi << 4 | lo).ok()
        })
        .collect()
}
