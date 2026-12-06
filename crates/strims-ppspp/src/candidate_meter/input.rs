// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A node's meter inputs as values (the [parent module](super) says what each
//! is to a candidate).

use strims_base::path::PathReading;
use strims_base::time::{Duration, Time};

use crate::codec::Stream;
use crate::meter_log::{BudgetFacts, MeterPick};
use crate::options::SeedAllocation;
use crate::push_read::PushReadReport;
use crate::runner::{FrameRead, PeerKey, SwarmKey};

/// What a write carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// A unit's frame pushed to a child.
    Push,
    /// A chunk's frame that answers a request.
    Answer,
    /// The protocol's control frames: STATEs, HAVEs, requests, NOT_YETs,
    /// pings.
    Control,
    /// The link measure's probes and echoes: not the runner's, so no input
    /// has it.
    Probe,
    /// Not the runner's: no input has it.
    Pad,
}

impl Class {
    pub const ALL: [Class; 5] = [
        Class::Push,
        Class::Answer,
        Class::Control,
        Class::Probe,
        Class::Pad,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Class::Push => "push",
            Class::Answer => "answer",
            Class::Control => "control",
            Class::Probe => "probe",
            Class::Pad => "pad",
        }
    }

    /// Whether the protocol's runner writes it.
    pub fn runner(self) -> bool {
        matches!(self, Class::Push | Class::Answer | Class::Control)
    }
}

/// One input as a candidate meter is handed it: the node's [`MeterInput`]
/// without what tells of the meter that drives the node. Which meter that is
/// ([`MeterInput::Meter`]) is never one, and no swarm has its budget
/// ([`SwarmFacts::budget`] is `None`), which is made of what that meter
/// reads. [`new`](Self::new) alone makes one, so no candidate is handed
/// either.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivered(MeterInput);

impl Delivered {
    /// `input` as a candidate is handed it; `None` where it isn't.
    pub fn new(mut input: MeterInput) -> Option<Delivered> {
        match &mut input {
            MeterInput::Meter(_) => return None,
            MeterInput::Tick(t) => {
                for swarm in &mut t.swarms {
                    swarm.budget = None;
                }
            }
            _ => {}
        }
        Some(Delivered(input))
    }

    /// The input.
    pub fn get(&self) -> &MeterInput {
        &self.0
    }
}

/// One input, in the order the node took it.
#[derive(Clone, Debug, PartialEq)]
pub enum MeterInput {
    /// The capacity the driver knows
    /// ([`Runner::set_upload_capacity`](crate::Runner::set_upload_capacity)).
    Hint(Option<u64>),
    /// Which meter drove the node changed. Never [`Delivered`].
    Meter(MeterPick),
    /// A peer came.
    PeerAdded(PeerKey),
    /// A peer went. The runner's removal gets no time: `clock` is that of
    /// the latest call that moved the runner's clock (a frame, a new peer, a
    /// tick), which may be before the input's time.
    PeerRemoved { peer: PeerKey, clock: Time },
    /// The kind of `peer`'s link, as the driver says
    /// ([`Runner::set_peer_link`](crate::Runner::set_peer_link)).
    Link { peer: PeerKey, kind: MeterLinkKind },
    /// A swarm came, of [`PushMode::Hybrid`](crate::PushMode::Hybrid) or not.
    SwarmAdded { swarm: SwarmKey, hybrid: bool },
    /// A swarm went.
    SwarmRemoved(SwarmKey),
    /// A frame to `peer` took `bytes` of `class`: a push or an answer of
    /// `swarm`, a push being of its `unit`, or the channels' other messages,
    /// which are of several swarms at once and so have neither
    /// ([`Control`](Self::Control) tells them apart). The frame's header is in
    /// its first data, or in the control of a frame without any.
    Taken {
        peer: PeerKey,
        class: Class,
        bytes: u64,
        swarm: Option<SwarmKey>,
        unit: Option<u32>,
    },
    /// Of the control bytes of the frame being written to `peer`, `bytes` are
    /// `swarm`'s channel's. These precede the frame's
    /// [`Taken`](Self::Taken) of [`Class::Control`], which counts them again,
    /// with the frame's header if it has no data.
    Control {
        peer: PeerKey,
        swarm: SwarmKey,
        bytes: u64,
    },
    /// The runner handed its driver a frame body of `bytes`, more than none,
    /// for `peer` (while any swarm is hybrid). The transport hasn't taken it yet
    /// ([`LinkWritten`](Self::LinkWritten)).
    Wrote { peer: PeerKey, bytes: u64 },
    /// The transport under `peer`'s link took `bytes` of the link into its
    /// send buffer, as the driver says
    /// ([`Runner::note_link_written`](crate::Runner::note_link_written)): a
    /// stream's writer finished a write, or an in-process data channel
    /// accepted one. They are the bytes of the vnic link in the node's own
    /// buffers, whoever's: of ppspp and of all else on it, with the link's
    /// framing. They aren't wire bytes, without the WebSocket's headers and
    /// pings, TLS, or SCTP and DTLS. Bytes taken before the runner has the
    /// peer aren't counted, nor a write that finishes after its removal. The
    /// input's time is when the node hears of the write's completion.
    LinkWritten { peer: PeerKey, bytes: u64 },
    /// Whether data is queued from now on: any the node would send, any for a
    /// peer whose link doesn't hold it back, and any push.
    Queued {
        backlog: bool,
        budget: bool,
        pushes: bool,
    },
    /// The schedulers asked the node's meter for its reading.
    Info,
    /// What `peer`'s transport holds unsent, as the driver says.
    Unsent { peer: PeerKey, bytes: Option<u64> },
    /// The runner's tick, while any swarm is hybrid.
    Tick(Box<MeterTick>),
    /// A frame from `peer`, as the transport read it.
    Received { peer: PeerKey, read: FrameRead },
    /// A chunk of a DATA message from `peer` in a hybrid swarm that may have
    /// been pushed: one the node has no request open for with it (`requested`
    /// false), or one of a stream it takes, or asks to take, from `peer`
    /// (`parent`). DATA doesn't say whether it is a push, so:
    ///
    /// - not `requested`: a push, or an answer that came after its request was
    ///   given up;
    /// - `requested` and `parent`: an answer, or a push that came after the
    ///   chunk was given up and asked of the parent.
    ///
    /// A push that comes after the stream was grafted away from the sender,
    /// its chunk asked of the sender again past its deadline, has a request
    /// open and no parent in it, so it isn't one: only its frame's
    /// [`Received`](Self::Received) tells of it.
    ///
    /// `stream` and `unit` ([`ReadUnit::unit`](crate::ReadUnit::unit)'s
    /// number) are the chunk's, and `bytes` what the message carried of it,
    /// without the trailing zeros it left out. It follows the
    /// [`Received`](Self::Received) of its frame, whether or not the data was
    /// new or verified.
    Pushed {
        peer: PeerKey,
        swarm: SwarmKey,
        unit: u32,
        stream: Stream,
        bytes: u32,
        requested: bool,
        parent: bool,
    },
}

/// What carries a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterLinkKind {
    Tcp,
    WebSocket,
    DataChannel,
    /// Anything else.
    Other,
}

/// The links, the reports and the node's facts at a tick.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterTick {
    /// Every peer's link, in the peers' order, as the driver measures it.
    pub links: Vec<(PeerKey, Option<PathReading>)>,
    /// The PUSH_READs taken since the tick before, as
    /// [`Runner::take_push_reads`](crate::Runner::take_push_reads) orders
    /// them.
    pub reports: Vec<PushReadReport>,
    /// The capacity the driver knows.
    pub hint: Option<u64>,
    /// The driver reads what every link's transport holds unsent.
    pub reads_unsent: bool,
    /// Every hybrid swarm that has channels, in the runner's order.
    pub swarms: Vec<SwarmFacts>,
    /// Those swarms' channels, by swarm.
    pub channels: Vec<ChannelFacts>,
}

/// A hybrid swarm's facts at a tick.
#[derive(Clone, Debug, PartialEq)]
pub struct SwarmFacts {
    pub swarm: SwarmKey,
    /// The node seeds it.
    pub seed: bool,
    /// How it allocates what it seeds.
    pub allocation: SeedAllocation,
    /// The seed's allocation is pinned
    /// ([`LegacyMut::pin_seed_allocation`](crate::LegacyMut::pin_seed_allocation)).
    pub pinned: bool,
    pub streams: u16,
    /// The store rate per stream with the push overhead, bytes per second,
    /// of the chunks stored in the last two seconds ...
    pub stream_rate: f64,
    /// ... and from all since the first; `None` before any.
    pub early_rate: Option<f64>,
    /// Since the first chunk was stored; zero before.
    pub elapsed: Duration,
    /// Channels whose handshake arrived.
    pub neighbours: usize,
    /// An adaptive seed's budget, from its first request or check, for the
    /// runner's own meters and the meter log: `None` in a [`Delivered`]
    /// input.
    pub budget: Option<BudgetFacts>,
    /// The subscribers of each stream.
    pub children: Vec<usize>,
    /// The one stream a node that doesn't seed forwards.
    pub interior: Option<Stream>,
    /// The open parent of each stream.
    pub parents: Vec<Option<PeerKey>>,
    /// The push rate the subscriptions commit, bytes per second: each at
    /// the stream's rate with the push overhead, by the source's clock over
    /// the newest whole munros written over two seconds; 0 before they are
    /// stored.
    pub committed: f64,
}

/// A hybrid swarm's channel at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelFacts {
    pub peer: PeerKey,
    pub swarm: SwarmKey,
    /// The streams the peer takes from us ...
    pub takes: usize,
    /// ... and those we take from it.
    pub gives: usize,
    /// The swarm's data queued for the peer, in bytes (the queued bins' chunks
    /// at the swarm's chunk size): pushes ...
    pub queued_push_bytes: u64,
    /// ... and answers.
    pub queued_answer_bytes: u64,
}
