// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat pane.

use super::*;

pub const STORIES: &[Story] = &[
    story("Chat/Room", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        nothing()
    }),
    story("Chat/Whispers", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        let mut key = b"jbpratt".to_vec();
        key.resize(32, 0);
        panel.open_whispers(key, "jbpratt");
        nothing()
    }),
    story("Chat/Menu Rooms", PANE, |w, p| {
        chat(w, p, World::Full);
        nothing()
    }),
    story("Chat/Menu Whispers", PANE, |w, p| {
        chat(w, p, World::Full);
        menu_page(w, "whispers")
    }),
    story("Chat/Menu Settings", PANE, |w, p| {
        chat(w, p, World::Full);
        menu_page(w, "settings")
    }),
    story("Chat/Menu Empty", PANE, |w, p| {
        chat(w, p, World::Quiet);
        nothing()
    }),
    story("Chat/Emotes", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        Box::new(move || {
            if let Some(b) =
                find::<gtk::MenuButton>(&w, &|b| b.tooltip_text().as_deref() == Some("Emotes"))
            {
                b.popup();
            }
        })
    }),
    story("Chat/Completions", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        Box::new(move || {
            if let Some(e) = find::<gtk::Entry>(&w, &|_| true) {
                e.grab_focus();
                e.set_text("Comf");
                e.set_position(-1);
            }
        })
    }),
];
