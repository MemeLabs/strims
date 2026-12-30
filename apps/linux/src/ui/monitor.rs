// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The activity monitor: what the node and the player are doing.

use adw::prelude::*;

use super::Ctx;

/// Opens the monitor over the window `parent` is in.
pub fn show(ctx: &Ctx, _parent: &impl IsA<gtk::Widget>) {
    ctx.toast("There is no activity monitor yet");
}
