// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The window around the views.

use super::*;

pub const STORIES: &[Story] = &[
    story("Layout/Directory", WINDOW, |w, p| {
        let (_, s) = shell(w, p, World::Full);
        room(&s)
    }),
    story("Layout/No Networks", WINDOW, |w, p| {
        shell(w, p, World::New);
        nothing()
    }),
    story("Layout/Nothing On", WINDOW, |w, p| {
        shell(w, p, World::Quiet);
        nothing()
    }),
    story("Layout/Chat Left", WINDOW, |w, p| {
        p.update(|p| (p.chat_left, p.wide_nav) = (true, true));
        let (_, s) = shell(w, p, World::Full);
        room(&s)
    }),
    story("Layout/Narrow", (480, 800), |w, p| {
        shell(w, p, World::Full);
        nothing()
    }),
    story("Layout/Tall Playing", (700, 1000), |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        room(&s)
    }),
    story("Layout/Chat Hidden", WINDOW, |w, p| {
        p.update(|p| p.show_chat = false);
        shell(w, p, World::Full);
        nothing()
    }),
    story("Layout/Theater", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        s.toggle_theater();
        room(&s)
    }),
    story("Layout/Full Chat", WINDOW, |w, p| {
        let (_, s) = shell(w, p, World::Full);
        s.toggle_full_chat();
        room(&s)
    }),
    story("Layout/Floating Player", WINDOW, |w, p| {
        p.update(|p| p.show_chat = false);
        let (ctx, _) = shell(w, p, World::Full);
        watch(&ctx, 0);
        ctx.go(Go::Directory(None));
        nothing()
    }),
    story("Layout/Mini Player", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        ctx.go(Go::Directory(None));
        room(&s)
    }),
];
