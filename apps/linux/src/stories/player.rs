// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The player.

use super::*;

pub const STORIES: &[Story] = &[
    story("Layout/Playing", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        let after = room(&s);
        Box::new(move || {
            after();
            s.player().show_controls();
        })
    }),
    story("Layout/Embed", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 9);
        room(&s)
    }),
];
