// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The views on fixed data, after the web storybook's stories.

pub mod fixtures;

use std::cell::Cell;

use adw::prelude::*;
use strims_proto::auth::v1::LinkedProfile;

use self::fixtures::{ROOM_KEY, World};
use crate::api::ApiError;
use crate::prefs::{Prefs, Scheme};
use crate::store::Store;
use crate::ui::landing::{Landing, Request};
use crate::ui::shell::Shell;
use crate::ui::{Ctx, Go};

/// A story: its name, its window's size, and what fills the window. What
/// `show` returns is done once the window shows.
pub struct Story {
    pub name: &'static str,
    pub size: (i32, i32),
    show: fn(&adw::ToastOverlay, &Store<Prefs>) -> After,
}

type After = Box<dyn FnOnce()>;

const WINDOW: (i32, i32) = (1372, 900);
const PANE: (i32, i32) = (420, 800);

const fn story(
    name: &'static str,
    size: (i32, i32),
    show: fn(&adw::ToastOverlay, &Store<Prefs>) -> After,
) -> Story {
    Story { name, size, show }
}

pub const STORIES: &[Story] = &[
    story("Landing/Profiles", (800, 700), |w, _| {
        landing(w).set_profiles(&profiles());
        nothing()
    }),
    story("Landing/Log In", (800, 700), |w, _| {
        landing(w).show_page("login");
        nothing()
    }),
    story("Landing/Sign Up", (800, 700), |w, _| {
        landing(w).set_profiles(&[]);
        nothing()
    }),
    story("Landing/Error", (800, 700), |w, _| {
        let request = Request::SignIn {
            address: String::new(),
            request: Default::default(),
        };
        landing(w).fail(&request, &ApiError::new("the password is wrong"));
        nothing()
    }),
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
    story("Layout/Mini Player", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        ctx.go(Go::Directory(None));
        room(&s)
    }),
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
    story("Settings/Profile", WINDOW, |w, p| {
        settings(w, p, "profile", &[])
    }),
    story("Settings/Devices", WINDOW, |w, p| {
        settings(w, p, "profile", &["Devices"])
    }),
    story("Settings/Appearance", WINDOW, |w, p| {
        settings(w, p, "appearance", &[])
    }),
    story("Settings/Networks", WINDOW, |w, p| {
        settings(w, p, "networks", &[])
    }),
    story("Settings/Network Create", WINDOW, |w, p| {
        settings(w, p, "network-create", &[])
    }),
    story("Settings/Network Join", WINDOW, |w, p| {
        settings(w, p, "network-join", &[])
    }),
    story("Settings/Network", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network"])
    }),
    story("Settings/Network Peers", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Peers"])
    }),
    story("Settings/Network Directory", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Directory"])
    }),
    story("Settings/Network Invite", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Create Invite"])
    }),
    story("Settings/Bootstraps", WINDOW, |w, p| {
        settings(w, p, "bootstraps", &[])
    }),
    story("Settings/Chat Servers", WINDOW, |w, p| {
        settings(w, p, "chat", &[])
    }),
    story("Settings/Chat Server", WINDOW, |w, p| {
        settings(w, p, "chat", &["test"])
    }),
    story("Settings/Emotes", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes"])
    }),
    story("Settings/Emote", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes", "NODDERS"])
    }),
    story("Settings/Video", WINDOW, |w, p| {
        settings(w, p, "video", &[])
    }),
    story("Settings/Channels", WINDOW, |w, p| {
        settings(w, p, "video", &["Channels"])
    }),
    story("Settings/Channel", WINDOW, |w, p| {
        settings(w, p, "video", &["Channels", "Create Channel"])
    }),
    story("Settings/Autoseed", WINDOW, |w, p| {
        settings(w, p, "autoseed", &[])
    }),
    story("Settings/Connections", WINDOW, |w, p| {
        settings(w, p, "vnic", &[])
    }),
    story("Settings/Debug", WINDOW, |w, p| {
        settings(w, p, "debug", &[])
    }),
];

impl Story {
    /// Fills `window` with the story; the result runs once it shows.
    pub fn show(&self, window: &adw::ApplicationWindow, scheme: Scheme) -> After {
        let prefs = Store::new(Prefs {
            scheme,
            ..Prefs::default()
        });
        let root = adw::ToastOverlay::new();
        window.set_content(Some(&root));
        window.set_default_size(self.size.0, self.size.1);
        (self.show)(&root, &prefs)
    }
}

fn nothing() -> After {
    Box::new(|| ())
}

fn profiles() -> Vec<LinkedProfile> {
    [("slug", ""), ("night_owl", "wss://strims.example.com/api")]
        .into_iter()
        .zip(1..)
        .map(|((name, address), id)| LinkedProfile {
            id,
            name: name.into(),
            server_address: address.into(),
            ..Default::default()
        })
        .collect()
}

/// Keeps `value` until the window `widget` is in is destroyed.
fn keep<T: 'static>(widget: &impl IsA<gtk::Widget>, value: T) {
    let value = Cell::new(Some(value));
    if let Some(window) = widget.root() {
        window.connect_destroy(move |_| drop(value.take()));
    }
}

fn landing(root: &adw::ToastOverlay) -> Landing {
    let landing = Landing::new();
    root.set_child(Some(landing.widget()));
    keep(root, landing.clone());
    landing
}

fn ctx(root: &adw::ToastOverlay, prefs: &Store<Prefs>, world: World) -> Ctx {
    Ctx::new(
        fixtures::api(world),
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        prefs.clone(),
        root,
    )
}

fn shell(root: &adw::ToastOverlay, prefs: &Store<Prefs>, world: World) -> (Ctx, Shell) {
    let ctx = ctx(root, prefs, world);
    let shell = Shell::new(&ctx);
    root.set_child(Some(shell.widget()));
    keep(root, shell.clone());
    (ctx, shell)
}

fn chat(
    root: &adw::ToastOverlay,
    prefs: &Store<Prefs>,
    world: World,
) -> (Ctx, crate::ui::chat::Panel) {
    let ctx = ctx(root, prefs, world);
    let panel = crate::ui::chat::Panel::new(&ctx);
    root.set_child(Some(panel.widget()));
    keep(root, panel.clone());
    (ctx, panel)
}

fn room(shell: &Shell) -> After {
    let shell = shell.clone();
    shell
        .chat()
        .open_room(fixtures::network_key(1), ROOM_KEY.to_vec(), "test");
    nothing()
}

fn watch(ctx: &Ctx, item: usize) {
    if let Some(listing) = fixtures::items().get(item).and_then(|i| i.listing.clone()) {
        ctx.go(Go::Watch {
            network_key: fixtures::network_key(1),
            listing,
        });
    }
}

fn menu_page(root: &adw::ToastOverlay, page: &'static str) -> After {
    let root = root.clone();
    Box::new(move || {
        if let Some(stack) = find::<adw::ViewStack>(&root, &|_| true) {
            stack.set_visible_child_name(page);
        }
    })
}

/// Opens the settings, then the rows with these titles in turn.
fn settings(
    root: &adw::ToastOverlay,
    prefs: &Store<Prefs>,
    page: &'static str,
    rows: &'static [&'static str],
) -> After {
    let (_, shell) = shell(root, prefs, World::Full);
    let root = root.clone();
    Box::new(move || {
        shell.open_settings(page);
        gtk::glib::spawn_future_local(async move {
            for title in rows {
                gtk::glib::timeout_future(std::time::Duration::from_millis(350)).await;
                let dialog = root.root().and_then(|w| find::<adw::Dialog>(&w, &|_| true));
                let Some(dialog) = dialog else { return };
                let row = find::<adw::ActionRow>(&dialog, &|r| {
                    r.title() == *title && r.is_activatable() && r.is_mapped()
                });
                if let Some(row) = row {
                    adw::prelude::ActionRowExt::activate(&row);
                }
            }
        });
    })
}

/// The first widget under `root` of type `T` that `f` picks.
pub fn find<T: IsA<gtk::Widget>>(
    root: &impl IsA<gtk::Widget>,
    f: &dyn Fn(&T) -> bool,
) -> Option<T> {
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(found) = c.downcast_ref::<T>().filter(|c| f(c)).cloned() {
            return Some(found);
        }
        if let Some(found) = find(&c, f) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}
