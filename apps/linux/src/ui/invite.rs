// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Joining a network by an invite.

use super::{Ctx, Go};

/// Asks whether to join the network `code` invites to.
pub fn show(ctx: &Ctx, _code: &str) {
    ctx.go(Go::Settings("network-join"));
}
