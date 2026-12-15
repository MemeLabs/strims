// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The viewer ramp: its steps, the health of each and when it stops.

/// A unit record a viewer read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    /// When it was read, in ms from the run's start.
    pub t_ms: i64,
    /// A key unique to the unit within its stream (its track and seq).
    pub seq: u64,
    /// Its read time less its publish time, in ms.
    pub lag_ms: i64,
}
