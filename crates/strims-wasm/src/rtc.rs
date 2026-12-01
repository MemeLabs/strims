// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! WebRTC in the worker: the [`SignalPort`] task between the node's
//! [`ProxyRtc`](strims_node_core::ProxyRtc) and the window's peer
//! connections, and the data channels the window hands over
//! ([`DcSocket`]).
//!
//! # The signal port
//!
//! Messages are plain objects with a `type`; `conn` is a connection id, a
//! JS-safe integer.
//!
//! | from | message | here |
//! |---|---|---|
//! | node | `Create` | posts `{type: "create", conn, iceServers, gatherTimeoutMs}` |
//! | node | `Describe` | posts `{type: "describe", conn, sdpType: "offer" \| "answer"}` |
//! | node | `SetRemote` | posts `{type: "remote", conn, description}`, the description's JSON |
//! | node | `Close` | posts `{type: "close", conn}` and forgets the connection |
//! | window | `{type: "channel", conn, channel}` | sets the transferred channel up at once and keeps it |
//! | window | `{type: "local", conn, description}` | `Signal(LocalDescription)`, or `Signal(Closed)` when the JSON doesn't parse |
//! | window | `{type: "connected", conn, maxMessageSize}` | `Signal(Connected)` |
//! | window | `{type: "closed", conn, reason}` | `Signal(Closed(reason))`, and forgets the connection |
//! | window | `{type: "visibility", hidden, forceHUP}` | when visible, hangs up lost WebSockets ([`crate::ws`]) |
//! | panic | | posts `{type: "fatal", message}` |
//!
//! Window messages about connections the node didn't create, or has
//! closed, are dropped; a channel for one is closed.
//!
//! **Attaching a channel.** Once the channel is open and `connected` has
//! arrived, in either order, the task sends `Input::Connected` with
//! `rtc: Some(conn)` and a link MTU of the smaller of `maxMessageSize` and
//! `DATA_CHANNEL_MTU`, or `DATA_CHANNEL_MTU` when the size is 0 or unknown.
//! A channel that closes before then is `Signal(Closed("data channel
//! closed"))`.
//!
//! # Data channels
//!
//! A transferred channel gets `binaryType = "arraybuffer"`, listeners that
//! fill its `Inbox`, and a `bufferedAmountLowThreshold` of half
//! `WebRtcConfig::max_buffered_amount`, all in the callback that received
//! it, before any of its events can be dispatched. As a link it has the
//! shared reader ([`crate::io`]) with no read timeout: ICE and the
//! connection state end a dead channel. Its writer sends while the
//! channel's `bufferedAmount` is below its pacer's cap
//! ([`ChannelPacer`](strims_node_core::rtc::pace::ChannelPacer), at most
//! `max_buffered_amount`), and otherwise waits for `bufferedamountlow` at
//! the pacer's mark; and while the load of the port's channels together is
//! below the host pacer's cap
//! ([`HostPacer`](strims_node_core::rtc::pace::HostPacer)), which it reads
//! again every [`HOST_POLL`] while it isn't: no channel's event tells when
//! the others drain. Dropping the last handle of a [`DcSocket`] closes the
//! channel.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::poll_fn;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

use js_sys::{Array, ArrayBuffer, Object, Reflect, Uint8Array};
use strims_base::time::Time;
use strims_node_core::rtc::pace::{
    ChannelPacer, HOST_POLL, HostCheck, HostHold, HostPacer, HostSum,
};
use strims_node_core::rtc::proxy::MAX_CONN_ID;
use strims_node_core::{
    Input, Inputs, Leftover, LinkEvent, LinkKey, RtcCommand, RtcConn, RtcInput, RtcSignal,
    SampleSource, TimerRecord, TimerSink, TimerSource, WriteWait,
};
use strims_vnic::LinkConfig;
use strims_vnic::webrtc::{DATA_CHANNEL_MTU, SessionDescription};
use tokio::sync::mpsc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    Event, MessageEvent, MessagePort, RtcDataChannel, RtcDataChannelState, RtcDataChannelType,
};

use crate::inbox::Inbox;
use crate::io::WasmTransport;
use crate::{clock, js, ws};
use strims_node_core::LinkTap;

/// What the port's and the channels' callbacks hand the task, in the order
/// they ran.
enum PortEvent {
    /// A transferred channel, already set up.
    Channel {
        conn: u64,
        socket: DcSocket,
    },
    /// A kept channel's `open` event.
    Open(u64),
    /// A kept channel's `close` event.
    ChannelClosed(u64),
    Local {
        conn: u64,
        description: String,
    },
    Connected {
        conn: u64,
        max_message_size: f64,
    },
    Closed {
        conn: u64,
        reason: String,
    },
}

/// A connection the node created and hasn't closed. At most
/// `EndpointConfig::max_connections` exist, as the proxy makes no more.
#[derive(Default)]
struct Slot {
    /// The channel, until it becomes a link.
    channel: Option<DcSocket>,
    /// `connected` arrived, with this `maxMessageSize`.
    connected: Option<f64>,
    /// The channel went to the node.
    attached: bool,
}

/// The task that owns the window's signal port (see the
/// [module docs](self)).
pub struct SignalPort {
    port: MessagePort,
    commands: mpsc::UnboundedReceiver<RtcCommand>,
    /// From the callbacks. Unbounded: the window sends a few messages per
    /// connection, and a channel two events, which the task takes as they
    /// come.
    events: mpsc::UnboundedReceiver<PortEvent>,
    on_message: Closure<dyn FnMut(MessageEvent)>,
    slots: BTreeMap<u64, Slot>,
}

impl fmt::Debug for SignalPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalPort")
            .field("connections", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl SignalPort {
    /// Takes over `port`, whose messages are handled from now on, and
    /// makes a panic post `fatal` on it. `commands` are the node's
    /// [`ProxyRtc`](strims_node_core::ProxyRtc)'s; `max_buffered_amount`
    /// is `WebRtcConfig::max_buffered_amount`. The channels' writers hand
    /// each host pacer poll to `timers` (`NodeConfig::timer_log`,
    /// [`TimerSource::Pacer`]).
    pub fn new(
        port: MessagePort,
        commands: mpsc::UnboundedReceiver<RtcCommand>,
        max_buffered_amount: usize,
        timers: Option<TimerSink>,
    ) -> SignalPort {
        let (events_tx, events) = mpsc::unbounded_channel();
        let host = Rc::new(Host {
            timers,
            ..Host::default()
        });
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            on_message(&events_tx, &e.data(), max_buffered_amount, &host);
        });
        // Setting `onmessage` starts the port, which delivers what it
        // buffered.
        port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        let fatal = port.clone();
        crate::log::set_fatal_hook(move |message| {
            let msg = object(&[("type", "fatal".into()), ("message", message.into())]);
            let _ = fatal.post_message(&msg);
        });
        SignalPort {
            port,
            commands,
            events,
            on_message,
            slots: BTreeMap::new(),
        }
    }

    /// Runs until the node's commands end, sending what the window reports
    /// to `inputs`.
    pub async fn run(mut self, inputs: Inputs<WasmTransport>) {
        loop {
            tokio::select! {
                biased;
                c = self.commands.recv() => match c {
                    Some(c) => self.command(c),
                    None => break,
                },
                Some(e) = self.events.recv() => self.event(e, &inputs).await,
            }
        }
    }

    fn command(&mut self, c: RtcCommand) {
        let msg = match c {
            RtcCommand::Create {
                conn,
                ice_servers,
                gather_timeout,
            } => {
                self.slots.insert(conn.0, Slot::default());
                let urls: Array = ice_servers.iter().map(|s| JsValue::from_str(s)).collect();
                object(&[
                    ("type", "create".into()),
                    ("conn", id(conn)),
                    ("iceServers", urls.into()),
                    (
                        "gatherTimeoutMs",
                        (gather_timeout.as_millis().max(0) as f64).into(),
                    ),
                ])
            }
            RtcCommand::Describe { conn, sdp_type } => object(&[
                ("type", "describe".into()),
                ("conn", id(conn)),
                ("sdpType", sdp_type.as_str().into()),
            ]),
            RtcCommand::SetRemote { conn, desc } => object(&[
                ("type", "remote".into()),
                ("conn", id(conn)),
                ("description", desc.to_json().into()),
            ]),
            RtcCommand::Close { conn } => {
                self.slots.remove(&conn.0);
                object(&[("type", "close".into()), ("conn", id(conn))])
            }
        };
        if let Err(e) = self.port.post_message(&msg) {
            tracing::debug!(error = %js::describe(&e), "signal port");
        }
    }

    async fn event(&mut self, e: PortEvent, inputs: &Inputs<WasmTransport>) {
        match e {
            PortEvent::Channel { conn, socket } => {
                // Unknown, or a second channel: dropping it closes it.
                let Some(slot) = self.slots.get_mut(&conn) else {
                    return;
                };
                if slot.attached || slot.channel.is_some() {
                    return;
                }
                if socket.closed() {
                    signal(
                        inputs,
                        conn,
                        RtcSignal::Closed("data channel closed".to_owned()),
                    )
                    .await;
                    return;
                }
                // It may have opened before its `open` listener was set.
                slot.channel = Some(socket);
                self.attach(conn, inputs).await;
            }
            PortEvent::Open(conn) => self.attach(conn, inputs).await,
            PortEvent::ChannelClosed(conn) => {
                // A link's reader reports its own channel closing.
                let Some(slot) = self.slots.get_mut(&conn) else {
                    return;
                };
                if slot.channel.as_ref().is_some_and(DcSocket::closed) {
                    slot.channel = None;
                    signal(
                        inputs,
                        conn,
                        RtcSignal::Closed("data channel closed".to_owned()),
                    )
                    .await;
                }
            }
            PortEvent::Local { conn, description } => {
                if !self.slots.contains_key(&conn) {
                    return;
                }
                let s = match SessionDescription::from_json(&description) {
                    Ok(d) => RtcSignal::LocalDescription(d),
                    Err(e) => RtcSignal::Closed(format!("invalid local description: {e}")),
                };
                signal(inputs, conn, s).await;
            }
            PortEvent::Connected {
                conn,
                max_message_size,
            } => {
                let Some(slot) = self.slots.get_mut(&conn) else {
                    return;
                };
                if slot.connected.is_some() {
                    return;
                }
                slot.connected = Some(max_message_size);
                signal(inputs, conn, RtcSignal::Connected).await;
                self.attach(conn, inputs).await;
            }
            PortEvent::Closed { conn, reason } => {
                if self.slots.remove(&conn).is_some() {
                    signal(inputs, conn, RtcSignal::Closed(reason)).await;
                }
            }
        }
    }

    /// Hands the connection's channel to the node once it is open and the
    /// connection is up.
    async fn attach(&mut self, conn: u64, inputs: &Inputs<WasmTransport>) {
        let Some(slot) = self.slots.get_mut(&conn) else {
            return;
        };
        let (Some(mms), false) = (slot.connected, slot.attached) else {
            return;
        };
        let Some(socket) = slot.channel.take_if(|c| c.open()) else {
            return;
        };
        slot.attached = true;
        let msg = Input::Connected {
            dial: None,
            transport: WasmTransport::Channel(socket),
            config: LinkConfig::webrtc().with_mtu(channel_mtu(mms)),
            leftover: Leftover::default(),
            notsent_lowat: None,
            rtc: Some(RtcConn(conn)),
            in_process: false,
        };
        let _ = inputs.send(msg).await;
    }
}

impl Drop for SignalPort {
    fn drop(&mut self) {
        // A later node's task may have taken the port over.
        let ours = self
            .port
            .onmessage()
            .is_some_and(|f| Object::is(f.as_ref(), self.on_message.as_ref()));
        if ours {
            self.port.set_onmessage(None);
        }
    }
}

/// A link MTU for a connection whose SCTP transport takes messages of up
/// to `max_message_size` bytes: 0 (or not a positive number) means the
/// channel's default.
fn channel_mtu(max_message_size: f64) -> usize {
    if max_message_size >= 1.0 {
        // `as` saturates; the value is at most DATA_CHANNEL_MTU here.
        max_message_size.min(DATA_CHANNEL_MTU as f64) as usize
    } else {
        DATA_CHANNEL_MTU
    }
}

async fn signal(inputs: &Inputs<WasmTransport>, conn: u64, signal: RtcSignal) {
    let input = RtcInput {
        conn: RtcConn(conn),
        signal,
    };
    let _ = inputs.send(Input::Signal(input)).await;
}

/// Handles one message from the window, in its callback.
fn on_message(
    events: &mpsc::UnboundedSender<PortEvent>,
    data: &JsValue,
    max_buffered: usize,
    host: &Rc<Host>,
) {
    let Some(kind) = property(data, "type").as_string() else {
        return;
    };
    if kind == "visibility" {
        if property(data, "hidden").as_bool() == Some(false) {
            ws::hang_up(property(data, "forceHUP").as_bool() == Some(true));
        }
        return;
    }
    let Some(conn) = property(data, "conn").as_f64().and_then(conn_id) else {
        return;
    };
    let text = |key| property(data, key).as_string().unwrap_or_default();
    let event = match kind.as_str() {
        "channel" => {
            let channel = property(data, "channel");
            if !channel.is_object() {
                return;
            }
            let socket = DcSocket::new(
                channel.unchecked_into(),
                conn,
                events.clone(),
                max_buffered,
                host,
            );
            PortEvent::Channel { conn, socket }
        }
        "local" => PortEvent::Local {
            conn,
            description: text("description"),
        },
        "connected" => PortEvent::Connected {
            conn,
            max_message_size: property(data, "maxMessageSize").as_f64().unwrap_or(0.0),
        },
        "closed" => PortEvent::Closed {
            conn,
            reason: text("reason"),
        },
        _ => return,
    };
    let _ = events.send(event);
}

/// A connection id from a JS number.
fn conn_id(v: f64) -> Option<u64> {
    (v.fract() == 0.0 && (0.0..=MAX_CONN_ID as f64).contains(&v)).then_some(v as u64)
}

fn id(conn: RtcConn) -> JsValue {
    // Ids are at most MAX_CONN_ID, which an f64 holds exactly.
    JsValue::from_f64(conn.0 as f64)
}

fn property(v: &JsValue, key: &str) -> JsValue {
    if !v.is_object() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn object(fields: &[(&str, JsValue)]) -> Object {
    let o = Object::new();
    for (k, v) in fields {
        let _ = Reflect::set(&o, &JsValue::from_str(k), v);
    }
    o
}

/// A wake-up for one waiting task, kept until it is taken.
#[derive(Debug, Default)]
struct Notify {
    fired: Cell<bool>,
    waker: RefCell<Option<Waker>>,
}

impl Notify {
    fn notify(&self) {
        self.fired.set(true);
        let waker = self.waker.borrow_mut().take();
        if let Some(w) = waker {
            w.wake();
        }
    }

    fn poll_wait(&self, cx: &mut Context<'_>) -> Poll<()> {
        if self.fired.replace(false) {
            return Poll::Ready(());
        }
        let old = self.waker.borrow_mut().replace(cx.waker().clone());
        drop(old);
        Poll::Pending
    }
}

/// The port's channels together ([`HostPacer`]).
#[derive(Default)]
struct Host {
    pacer: RefCell<HostPacer>,
    /// Bound: the port's open channels.
    channels: RefCell<Vec<Weak<Dc>>>,
    /// Where the writers' host polls go ([`SignalPort::new`]).
    timers: Option<TimerSink>,
}

impl Host {
    /// Every channel's buffered amount at `now`; forgets the channels
    /// dropped.
    fn sum(&self, now: Time) -> HostSum {
        let mut sum = HostSum::default();
        self.channels.borrow_mut().retain(|w| {
            let Some(dc) = w.upgrade() else {
                return false;
            };
            let b = dc.channel.buffered_amount() as usize;
            sum.add(&dc.pacer.borrow(), now, b, dc.waits.get());
            true
        });
        sum
    }

    /// A channel writer's check of the host at `now`, in its hold, if any,
    /// `hold`.
    fn check(&self, now: Time, hold: &mut HostHold) -> HostCheck {
        let sum = self.sum(now);
        hold.check(now, &mut self.pacer.borrow_mut(), &sum)
    }
}

thread_local! {
    /// Every live data channel, for [`buffered_amount`], and the next one's
    /// key. An entry lives as long as its channel's [`DcSocket`].
    static CHANNELS: RefCell<(u64, BTreeMap<u64, RtcDataChannel>)> = RefCell::default();
}

/// The `bufferedAmount` of this thread's channel `id` ([`DcSocket::id`]),
/// while it lives.
pub(crate) fn buffered_amount(id: u64) -> Option<u64> {
    CHANNELS.with(|c| {
        let c = c.borrow();
        Some(u64::from(c.1.get(&id)?.buffered_amount()))
    })
}

/// A data channel the window transferred. Dropping the last handle closes
/// it.
pub struct DcSocket(Rc<Dc>);

struct Dc {
    channel: RtcDataChannel,
    /// The channel's key in `CHANNELS`.
    id: u64,
    inbox: Inbox,
    /// The link log, once the channel is a link ([`DcSocket::set_log`]),
    /// and the messages and bytes that arrived before it.
    log: Rc<RefCell<LinkTap>>,
    before: Rc<Cell<(u64, u64)>>,
    /// `bufferedamountlow`, or the channel ending.
    low: Rc<Notify>,
    pacer: RefCell<ChannelPacer>,
    /// Its pacer refused the last send: it waits on its own cap.
    waits: Cell<bool>,
    host: Rc<Host>,
    _on_open: Closure<dyn FnMut()>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(Event)>,
    _on_close: Closure<dyn FnMut()>,
    _on_low: Closure<dyn FnMut()>,
}

impl fmt::Debug for DcSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DcSocket")
            .field("ready_state", &self.0.channel.ready_state())
            .finish()
    }
}

impl Drop for Dc {
    fn drop(&mut self) {
        let _ = CHANNELS.try_with(|c| c.borrow_mut().1.remove(&self.id));
        let c = &self.channel;
        c.set_onopen(None);
        c.set_onmessage(None);
        c.set_onerror(None);
        c.set_onclose(None);
        c.set_onbufferedamountlow(None);
        c.close();
        self.inbox.end("data channel closed");
    }
}

impl DcSocket {
    /// Sets up connection `conn`'s channel. Its `open` and `close` events
    /// also go to the signal task, while it keeps the channel.
    fn new(
        channel: RtcDataChannel,
        conn: u64,
        events: mpsc::UnboundedSender<PortEvent>,
        max_buffered: usize,
        host: &Rc<Host>,
    ) -> DcSocket {
        channel.set_binary_type(RtcDataChannelType::Arraybuffer);
        channel
            .set_buffered_amount_low_threshold(u32::try_from(max_buffered / 2).unwrap_or(u32::MAX));
        let inbox = Inbox::new();
        let low = Rc::new(Notify::default());
        let log = Rc::new(RefCell::new(LinkTap::default()));
        let before = Rc::new(Cell::new((0, 0)));
        let on_open = {
            let (inbox, events) = (inbox.clone(), events.clone());
            Closure::<dyn FnMut()>::new(move || {
                inbox.set_open();
                let _ = events.send(PortEvent::Open(conn));
            })
        };
        let on_message = {
            let (inbox, log, before) = (inbox.clone(), log.clone(), before.clone());
            Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
                let read = clock::stamp();
                match e.data().dyn_into::<ArrayBuffer>() {
                    Ok(b) => {
                        let len = b.byte_length() as usize;
                        let log = log.borrow();
                        if log.on() {
                            log.record(LinkEvent::Arrived(len));
                        } else {
                            let (n, bytes) = before.get();
                            before.set((n + 1, bytes + len as u64));
                        }
                        inbox.push(Uint8Array::new(&b), read);
                    }
                    Err(_) => inbox.end("unexpected text message"),
                }
            })
        };
        // An RTCErrorEvent; `close` follows.
        let on_error = {
            let (inbox, low) = (inbox.clone(), low.clone());
            Closure::<dyn FnMut(Event)>::new(move |e: Event| {
                let error = property(&e, "error");
                let reason = if error.is_undefined() {
                    "data channel error".to_owned()
                } else {
                    js::describe(&error)
                };
                inbox.end(&reason);
                low.notify();
            })
        };
        let on_close = {
            let (inbox, low) = (inbox.clone(), low.clone());
            Closure::<dyn FnMut()>::new(move || {
                inbox.end("data channel closed");
                low.notify();
                let _ = events.send(PortEvent::ChannelClosed(conn));
            })
        };
        let on_low = {
            let (low, log, channel) = (low.clone(), log.clone(), channel.clone());
            Closure::<dyn FnMut()>::new(move || {
                let log = log.borrow();
                if log.on() {
                    log.record(LinkEvent::Low {
                        source: SampleSource::WebRtc,
                        buffered: u64::from(channel.buffered_amount()),
                    });
                }
                low.notify();
            })
        };
        channel.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        channel.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        channel.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        channel.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        channel.set_onbufferedamountlow(Some(on_low.as_ref().unchecked_ref()));
        if channel.ready_state() == RtcDataChannelState::Open {
            inbox.set_open();
        }
        let id = CHANNELS.with(|c| {
            let (next, channels) = &mut *c.borrow_mut();
            let id = *next;
            *next += 1;
            channels.insert(id, channel.clone());
            id
        });
        let dc = Rc::new(Dc {
            channel,
            id,
            inbox,
            log,
            before,
            low,
            pacer: RefCell::new(ChannelPacer::default()),
            waits: Cell::new(false),
            host: host.clone(),
            _on_open: on_open,
            _on_message: on_message,
            _on_error: on_error,
            _on_close: on_close,
            _on_low: on_low,
        });
        host.channels.borrow_mut().push(Rc::downgrade(&dc));
        DcSocket(dc)
    }

    pub(crate) fn inbox(&self) -> Inbox {
        self.0.inbox.clone()
    }

    /// The channel's name in this thread ([`buffered_amount`]).
    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }

    /// Hands the link log what the channel does from now on: its messages
    /// as they arrive, as one record those that arrived before, and its
    /// `bufferedamountlow` events.
    pub(crate) fn set_log(&self, log: LinkTap) {
        let (_, bytes) = self.0.before.replace((0, 0));
        if bytes > 0 {
            log.record(LinkEvent::Arrived(
                usize::try_from(bytes).unwrap_or(usize::MAX),
            ));
        }
        *self.0.log.borrow_mut() = log;
    }

    fn open(&self) -> bool {
        self.0.channel.ready_state() == RtcDataChannelState::Open
    }

    fn closed(&self) -> bool {
        matches!(
            self.0.channel.ready_state(),
            RtcDataChannelState::Closing | RtcDataChannelState::Closed
        )
    }

    /// Sends `buf` as one message once the channel holds less than its
    /// pacer's cap (`max_buffered` bytes at most) and the host's pacer
    /// admits it. Returns the buffered amount it sent at. Hands the link
    /// log each reading of the amount it decides on, and each hold.
    async fn send(&self, buf: &[u8], max_buffered: usize) -> Result<u32, String> {
        let c = &self.0.channel;
        let log = self.0.log.borrow().clone();
        let mut hold = HostHold::default();
        let buffered = loop {
            if c.ready_state() != RtcDataChannelState::Open {
                return Err(self
                    .0
                    .inbox
                    .ended()
                    .unwrap_or_else(|| "data channel closed".to_owned()));
            }
            let b = c.buffered_amount();
            let now = clock::now();
            let mark = {
                let mut pacer = self.0.pacer.borrow_mut();
                pacer.observe(now, b as usize);
                let may = pacer.may_write(now, b as usize, max_buffered);
                self.0.waits.set(!may);
                (!may).then(|| pacer.low_mark(now, max_buffered))
            };
            log.record(LinkEvent::Checked {
                source: SampleSource::WebRtc,
                buffered: u64::from(b),
                low: mark.map(|m| m as u64),
            });
            if let Some(mark) = mark {
                c.set_buffered_amount_low_threshold(u32::try_from(mark).unwrap_or(u32::MAX));
                log.record(LinkEvent::Held(WriteWait::Channel));
                poll_fn(|cx| self.0.low.poll_wait(cx)).await;
                continue;
            }
            let host = &self.0.host;
            let HostCheck::Poll { repoll } = host.check(now, &mut hold) else {
                break b;
            };
            if !repoll {
                log.record(LinkEvent::Held(WriteWait::Host));
            }
            let armed = host.timers.as_ref().map(|_| clock::precise_now());
            clock::Sleep::until(now + HOST_POLL).await;
            if let (Some(log), Some(armed)) = (&host.timers, armed) {
                (log.0)(TimerRecord {
                    source: TimerSource::Pacer,
                    armed,
                    deadline: now + HOST_POLL,
                    fired: clock::precise_now(),
                    requested: HOST_POLL,
                    repoll: Some(repoll),
                });
            }
        };
        c.send_with_u8_array(buf).map_err(|e| js::describe(&e))?;
        let now = clock::now();
        self.0.pacer.borrow_mut().wrote(now, buf.len());
        self.0.host.pacer.borrow_mut().wrote(now, buf.len());
        Ok(buffered)
    }
}

/// Writes the node's buffers to the channel, returning each, and closes
/// the channel when the node drops the link. `buffered` gets the
/// channel's buffered amount after each send.
pub(crate) async fn writer(
    link: LinkKey,
    channel: DcSocket,
    mut writes: mpsc::Receiver<Vec<u8>>,
    inputs: Inputs<WasmTransport>,
    max_buffered: usize,
    buffered: Option<Arc<AtomicU64>>,
    log: LinkTap,
) {
    while let Some(buf) = writes.recv().await {
        match log
            .write(buf.len(), None, channel.send(&buf, max_buffered))
            .await
        {
            Err(error) => {
                let _ = inputs.send(Input::LinkDown { link, error }).await;
                return;
            }
            Ok(b) => {
                if let Some(g) = &buffered {
                    g.store(u64::from(b) + buf.len() as u64, Ordering::Relaxed);
                }
            }
        }
        if inputs.send(Input::WriteDone { link, buf }).await.is_err() {
            return;
        }
    }
    channel.0.channel.close();
}
