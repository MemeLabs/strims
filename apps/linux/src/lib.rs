// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The Linux desktop app: a GTK 4 and libadwaita UI over the frontend API
//! the web UI uses, with the node ([`strims_svc`]) in the same process.
//!
//! - [`node`] runs the node on a thread of its own.
//! - [`api`] is the UI's handle to the frontend API: that node's, a remote
//!   service's, or a mock's.
//! - [`logins`] keeps the profiles signed in to on this device.
//! - [`prefs`] keeps this device's preferences.
//! - [`listings`], [`networks`], [`chat`], [`command`], [`cues`], [`embed`],
//!   [`format`], [`metrics`], [`rate`] and [`share`] are the state behind the
//!   views, free of GTK.
//! - [`links`] is the app's links and the pages gone through.
//! - [`media`] plays a swarm's stream.
//! - [`ui`] is the views.
//! - [`picture`] compares the storybook's pictures.
//! - [`stories`] shows the views on fixed data, for the storybook and the
//!   tests.
//!
//! GTK's objects live on the main thread, where every [`api::Api`] call is
//! awaited; only messages cross to the node's.

pub mod api;
pub mod chat;
pub mod command;
pub mod cues;
pub mod embed;
pub mod format;
pub mod links;
pub mod listings;
pub mod logins;
pub mod media;
pub mod metrics;
pub mod networks;
pub mod node;
pub mod picture;
pub mod prefs;
pub mod rate;
pub mod share;
pub mod store;
pub mod stories;
pub mod ui;
