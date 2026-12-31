// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat pane.

use strims_proto::chat::v1 as chat_proto;

use super::*;
use crate::ui::chat::Topic;

/// The pane, on a high window.
const TALL: (i32, i32) = (PANE.0, 900);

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
    story("Chat/Gem Menu", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), vec![102; 32], "spoilers");
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        Box::new(move || {
            if let Some(gem) = find::<gtk::Button>(&w, &|b| b.has_css_class("tab")) {
                press(&gem, 3, 20.0, 20.0);
            }
        })
    }),
    story("Chat/Whispers Row Menu", PANE, |w, p| {
        chat(w, p, World::Full);
        let (page, w) = (menu_page(w, "whispers"), w.clone());
        Box::new(move || {
            page();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                if let Some(row) = find::<adw::ActionRow>(&w, &|r| r.title() == "jbpratt") {
                    press(&row, 3, 60.0, 20.0);
                }
            });
        })
    }),
    story("Chat/Mini Chats", WINDOW, |w, p| mini_chats(w, p)),
    story("Chat/Mini Chats Swapped", WINDOW, |w, p| {
        p.update(|p| p.chat_left = true);
        mini_chats(w, p)
    }),
    story("Chat/User Menu", PANE, |w, p| {
        let (ctx, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        when_placed(&w.clone(), move || {
            ctx.chat.update(|s| {
                let tag = chat_proto::UiConfigTag {
                    peer_key: fixtures::peer_key("soadsoap"),
                    color: "purple".into(),
                    ..Default::default()
                };
                s.tags.insert(tag.peer_key.clone(), tag);
            });
            open_user_menu(&w, "soadsoap");
        })
    }),
    story("Chat/User Menu Nothing Watched", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        when_placed(&w.clone(), move || open_user_menu(&w, "widdlez"))
    }),
    story("Chat/Emotes", PANE, |w, p| {
        emote_menu(w, p, Topic::Room(ROOM_KEY.to_vec()), "")
    }),
    story("Chat/Emotes Found", PANE, |w, p| {
        emote_menu(w, p, Topic::Room(ROOM_KEY.to_vec()), "an")
    }),
    story("Chat/Modifiers", TALL, |w, p| {
        let (_, panel) = chat(w, p, World::Styled);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        nothing()
    }),
    story("Chat/Modifiers Spoiler Open", TALL, |w, p| {
        let (_, panel) = chat(w, p, World::Styled);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        Box::new(move || open_spoilers(&w))
    }),
    story("Chat/Modifiers Off", TALL, |w, p| {
        let (ctx, panel) = chat(w, p, World::Styled);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        Box::new(move || ctx.chat.update(|s| s.config.emote_modifiers = false))
    }),
    story("Chat/Emotes Styled", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Styled);
        panel.open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
        let w = w.clone();
        Box::new(move || {
            let menu = find::<gtk::MenuButton>(&w, &|b| b.is_mapped());
            if let Some(menu) = menu {
                menu.popup();
            }
        })
    }),
    story("Chat/Emoji", PANE, |w, p| {
        emote_menu(w, p, Topic::Whisper(fixtures::peer_key("jbpratt")), "hand")
    }),
    story("Chat/Emoji Tones", PANE, |w, p| {
        let (_, panel) = chat(w, p, World::Full);
        panel.open_whispers(fixtures::peer_key("jbpratt"), "jbpratt");
        let w = w.clone();
        Box::new(move || {
            let menu = find::<gtk::MenuButton>(&w, &|b| b.is_mapped());
            let Some(menu) = menu else { return };
            menu.popup();
            let tones = menu.popover();
            let tones = tones.and_then(|p| find::<gtk::ToggleButton>(&p, &|_| true));
            let Some(tones) = tones else { return };
            let ready = tones.clone();
            once(move || ready.height() > 0, move || tones.set_active(true))();
        })
    }),
    story("Chat/Emoji Long Name", PANE, |w, p| {
        let whispers = Topic::Whisper(fixtures::peer_key("jbpratt"));
        emote_menu(w, p, whispers, "thumb crossed")
    }),
    story("Chat/Emoji None Found", PANE, |w, p| {
        emote_menu(w, p, Topic::Whisper(fixtures::peer_key("jbpratt")), "zzzz")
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

/// Does this once `ready`, as a busy machine takes its time.
fn once(ready: impl Fn() -> bool + 'static, f: impl FnOnce() + 'static) -> After {
    Box::new(move || {
        gtk::glib::spawn_future_local(async move {
            for _ in 0..500 {
                if ready() {
                    return f();
                }
                gtk::glib::timeout_future(std::time::Duration::from_millis(20)).await;
            }
        });
    })
}

/// Does this once the room's messages have their places.
fn when_placed(w: &adw::ToastOverlay, f: impl FnOnce() + 'static) -> After {
    let w = w.clone();
    let ready = move || {
        find::<gtk::TextView>(&w, &|t| t.is_mapped())
            .is_some_and(|v| v.iter_location(&v.buffer().end_iter()).y() > 100)
    };
    once(ready, f)
}

/// Opens the spoilers.
fn open_spoilers(w: &adw::ToastOverlay) {
    if let Some(text) = find::<gtk::TextView>(w, &|t| t.is_mapped()) {
        let (start, end) = text.buffer().bounds();
        text.buffer().remove_tag_by_name("spoiler", &start, &end);
    }
}

/// A thread's emote menu, searched, with an item's details.
fn emote_menu(w: &adw::ToastOverlay, p: &Store<Prefs>, topic: Topic, query: &'static str) -> After {
    let (ctx, panel) = chat(w, p, World::Full);
    match topic {
        Topic::Room(key) => panel.open_room(fixtures::network_key(1), key, "test"),
        Topic::Whisper(key) => panel.open_whispers(key, "jbpratt"),
    }
    let w = w.clone();
    Box::new(move || {
        if !query.is_empty() {
            ctx.chat
                .update(|s| s.config.emoji_skin_tone = "\u{1f3fd}".into());
        }
        let menu = find::<gtk::MenuButton>(&w, &|b| b.is_mapped());
        let Some(menu) = menu else { return };
        menu.popup();
        let Some(popover) = menu.popover() else {
            return;
        };
        if let Some(search) = find::<gtk::SearchEntry>(&popover, &|_| true) {
            search.set_text(query);
        }
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            let named = |b: &gtk::Button| b.has_css_class("cell");
            let cells = popover
                .first_child()
                .and_then(|_| find::<gtk::Button>(&popover, &named));
            if let Some(cell) = cells {
                cell.grab_focus();
            }
        });
    })
}

/// Rooms popped out, the newest minimized before its messages came.
fn mini_chats(w: &adw::ToastOverlay, p: &Store<Prefs>) -> After {
    let (_, shell) = shell(w, p, World::Full);
    let w = w.clone();
    let bar = shell.chat().mini_bar().clone();
    let ready = move || bar.is_mapped() && bar.width() > 0;
    once(ready, move || {
        let panel = shell.chat();
        let network = || fixtures::network_key(1);
        panel.open_room(network(), vec![102; 32], "spoilers");
        panel.open_room(network(), ROOM_KEY.to_vec(), "test");
        panel.pop_out(&Topic::Room(ROOM_KEY.to_vec()));
        panel.open_room(network(), vec![103; 32], "music");
        panel.pop_out(&Topic::Room(vec![103; 32]));
        if let Some(b) = find::<gtk::Button>(&w, &|b| b.has_css_class("title")) {
            b.emit_clicked();
        }
    })
}
