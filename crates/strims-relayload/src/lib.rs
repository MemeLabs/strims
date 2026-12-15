// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A load tool for strims-svc relays. A home publishes a profile's streams,
//! a relay is paired and assigned their swarms as fleetd assigns them, and
//! viewers in this process join from the relay's vended invitations,
//! ramped until their delivery degrades.

pub mod fields;
pub mod home;
pub mod profile;
pub mod ramp;
pub mod relay;
pub mod run;
pub mod sample;
pub mod shard;
pub mod tables;
pub mod tls;
pub mod viewer;
