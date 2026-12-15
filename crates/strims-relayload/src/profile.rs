// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Stream:viewer profiles: the streams a run publishes and how its viewers
//! split across them.

/// The most streams a profile has: a relay carries at most this many
/// swarms (infra/pkg/fleet's `MaxSwarms`, autoseed's `max_seeds`).
pub const MAX_STREAMS: usize = 8;

/// A run's streams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub streams: Vec<Stream>,
}

/// One stream of a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub name: Option<String>,
    pub bitrate_bps: u64,
    pub share: Share,
}

/// How a stream takes viewers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// Its weight among the weighted streams: its share of the ramping
    /// viewers.
    Weight(u32),
    /// A fixed count of viewers, joined in the first step and held.
    Fixed(u32),
}
