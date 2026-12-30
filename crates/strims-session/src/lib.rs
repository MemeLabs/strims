// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Profile sessions.
//!
//! A [`Session`] is a signed-in profile on this device: its open store and
//! its profile record. The [`Manager`] opens at most one session per
//! profile, records this device's sign-in, and its name if it has one, on
//! the profile's device record, and has the driver start the session's
//! runtime (its node, replication and services) through a
//! [`SessionFactory`].
//!
//! A frontend connection starts with only [`AuthService`] bound. Signing
//! in or up starts or joins the profile's session and binds the session's
//! frontend services on the same connection. [`bind_frontends`] binds
//! those that need only the session's store: its profile and devices,
//! replication, the user's notifications ([`NotificationService`]) and
//! this device's vnic config ([`VnicFrontend`]).
//!
//! The driver runs its node under the vnic config with [`run_vnic`],
//! through a [`VnicHost`].

mod auth;
mod manager;
mod notification;
mod profile;
mod vnic;

use strims_proto::ErrorCoded;
use strims_proto::auth::v1::errors::ErrorCode;
use strims_proto::service::Error as RpcError;

pub use auth::AuthService;
pub use manager::{Manager, Session, SessionFactory};
pub use notification::NotificationService;
pub use profile::{ProfileService, bind_frontends};
pub use vnic::{
    Ceilings, VnicCeilings, VnicFrontend, VnicHost, VnicLimits, read_vnic_limits, run_vnic,
    vnic_limits,
};

/// The RPC error a store or session start error answers with.
pub(crate) fn rpc_error(e: impl ErrorCoded) -> RpcError {
    e.to_rpc()
}

/// A refusal of the session's own, with its code.
pub(crate) fn refuse(code: ErrorCode, message: impl Into<String>) -> RpcError {
    RpcError::new(code, message)
}
