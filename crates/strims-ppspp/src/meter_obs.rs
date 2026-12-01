// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What an upload meter observes: a node's links as every transport offers
//! them ([`Obs`]), and what the node's policy tells its meters at each
//! reading ([`Ctx`]). The meter bench (strims-sim's `bench::meter`) feeds
//! its meters these, a node its [`crate::uplink_meter`] some of them
//! ([`crate::uplink_meter::node`]), and [`crate::looped_meter`] reads them.

use strims_base::time::{Duration, Time};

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
    /// The link measure's probes and echoes.
    Probe,
    /// A meter's padding.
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

    /// Whether the protocol's runner writes it (its upload meter counts it).
    pub fn runner(self) -> bool {
        matches!(self, Class::Push | Class::Answer | Class::Control)
    }
}

/// A unit's arrival at a neighbour, as it reports it: its read times in
/// its own clock (µs), which the node can't relate to its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitReport {
    /// The id the node's [`Obs::Taken`] of it gave, one of its own on the
    /// link.
    pub unit: u32,
    /// When the read that brought the unit's first byte returned, and the
    /// one that completed its last frame.
    pub first_us: i64,
    pub last_us: i64,
    pub bytes: u32,
    /// Each frame's completion and bytes, in order.
    pub frames: Vec<(i64, u32)>,
}

/// A neighbour's report, in its STATE.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Units it completed since its last report.
    pub units: Vec<UnitReport>,
    /// Bytes it read from the link since its last report, and when its
    /// clock read that report's and this one's.
    pub bytes: u64,
    pub from_us: i64,
    pub to_us: i64,
}

/// One observation, as the node's link layer sees it.
#[derive(Clone, Copy, Debug)]
pub enum Obs<'a> {
    /// The node queued bytes for a link, above its link buffer (the
    /// runner's queue).
    Queued {
        link: usize,
        bytes: u64,
        class: Class,
        unit: Option<u32>,
    },
    /// The link's writer took them into the link's stream.
    Taken {
        link: usize,
        bytes: u64,
        class: Class,
        unit: Option<u32>,
    },
    /// Queued bytes the node dropped (their neighbour left).
    Dropped {
        link: usize,
        bytes: u64,
    },
    /// The transport took a write of `bytes` begun at `began`.
    Wrote {
        link: usize,
        bytes: u64,
        began: Time,
    },
    /// A probe went into the link's stream, after the bytes taken so far.
    Probe {
        link: usize,
        nonce: u32,
    },
    /// Its echo came back.
    Echo {
        link: usize,
        nonce: u32,
    },
    Report {
        link: usize,
        report: &'a Report,
    },
    /// The transport's unsent bytes (a data channel's buffered amount). A
    /// link's producer sends none after the link's transport closed, or a
    /// last one of 0. A sample of an absent link is otherwise taken as that
    /// link's level, for a transport that drains on after its neighbour
    /// left, and holds until the link's next sample or change of presence.
    Unsent {
        link: usize,
        bytes: u64,
    },
    /// The link's neighbour joined or left.
    Present {
        link: usize,
        present: bool,
    },
}

/// Whether the node seeds the stream or relays a copy it receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Seed,
    Relay,
}

/// What the node's policy tells its meters at each reading.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub role: Role,
    /// The budget is cut: a check lowered it to fewer copies because its
    /// capacity reading fell, not the stream's rate or the node's other load
    /// alone, and it has bound the copies since ([`crate::uplink_meter::node`], "A budget it
    /// drives"). In the bench one that another meter drives is cut once it was
    /// lowered, and stays so, as main's window does; so is a swarm sim's
    /// replayed (hack/looped-meter's sim_obs.py).
    pub cut: bool,
    /// The copies the budget pays for, rounded down, at least one, whoever
    /// takes them: more than the neighbours there are, or than the window lets
    /// them have, where a reading paid for more. Before it is measured those
    /// in effect, which a replayed swarm sim's are throughout unless its lines
    /// were made with `copies="paid"`.
    pub copies: usize,
    /// A copy's rate, bytes per second.
    pub copy_rate: f64,
    /// The run's elapsed time.
    pub elapsed: Duration,
}
