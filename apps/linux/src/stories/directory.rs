// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The directory and its search.

use super::*;

pub const STORIES: &[Story] = &[
    story("Directory/Search", WINDOW, |w, p| {
        let (_, s) = shell(w, p, World::Full);
        search(w, &s, "s")
    }),
    story("Directory/Search Narrow", (480, 800), |w, p| {
        let (_, s) = shell(w, p, World::Full);
        search(w, &s, "e")
    }),
    story("Directory/Search Long Titles", WINDOW, |w, p| {
        let (_, s) = shell(w, p, World::Full);
        search(w, &s, "marathon")
    }),
    story("Directory/Add Stream", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        ctx.go(Go::Directory(Some(fixtures::network_key(2))));
        search(w, &s, "https://www.twitch.tv/psrngafk")
    }),
];

fn search(root: &adw::ToastOverlay, shell: &Shell, query: &'static str) -> After {
    let (root, shell) = (root.clone(), shell.clone());
    Box::new(move || {
        shell.focus_search();
        if let Some(entry) = find::<gtk::SearchEntry>(&root, &|e| e.is_mapped()) {
            entry.set_text(query);
            entry.set_position(-1);
        }
    })
}
