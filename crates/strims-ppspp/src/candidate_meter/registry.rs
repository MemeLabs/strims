// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The candidate meters by name: a line each, and nothing else.

use super::CandidateMeter;

/// A new meter of one node.
type Make = fn() -> Box<dyn CandidateMeter>;

/// Each candidate's name and how it is made. `main` and `uplink` are taken by
/// the replay's references.
const CANDIDATES: &[(&str, Make)] = &[("upmeter", || Box::new(super::upmeter::Meter::new()))];

/// A new meter of one node by `name`, if there is a candidate of it.
pub fn candidate(name: &str) -> Option<Box<dyn CandidateMeter>> {
    CANDIDATES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, make)| make())
}
