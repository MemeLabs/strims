// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The views on fixed data, after the web storybook's stories.

mod chat;
mod directory;
pub mod fixtures;
mod landing;
mod layout;
mod monitor;
mod people;
mod player;
mod settings;
pub mod styled;

use std::cell::Cell;

use adw::prelude::*;
use strims_proto::auth::v1::LinkedProfile;

use self::fixtures::{ROOM_KEY, World};
pub use self::monitor::watch as metrics;
use crate::api::{ApiError, Reply};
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

/// Every story.
pub fn all() -> impl Iterator<Item = &'static Story> {
    [
        landing::STORIES,
        layout::STORIES,
        player::STORIES,
        directory::STORIES,
        people::STORIES,
        chat::STORIES,
        monitor::STORIES,
        settings::STORIES,
    ]
    .into_iter()
    .flatten()
}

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
    // Its window may close before the last step.
    let root = root.downgrade();
    Box::new(move || {
        shell.open_settings(page);
        gtk::glib::spawn_future_local(async move {
            for title in rows {
                gtk::glib::timeout_future(std::time::Duration::from_millis(350)).await;
                let window = root.upgrade().and_then(|r| r.root());
                let dialog = window.and_then(|w| find::<adw::Dialog>(&w, &|_| true));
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

/// Presses a button of the mouse on a widget, for what its click gestures do.
pub fn press(widget: &impl IsA<gtk::Widget>, button: u32, x: f64, y: f64) {
    for controller in widget.observe_controllers().iter::<gtk::glib::Object>() {
        let click = controller.ok().and_downcast::<gtk::GestureClick>();
        if let Some(click) = click.filter(|c| c.button() == button) {
            click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
        }
    }
}

/// Presses a key on a widget, for what its key controllers do.
pub fn type_key(widget: &impl IsA<gtk::Widget>, key: gtk::gdk::Key, mods: gtk::gdk::ModifierType) {
    for controller in widget.observe_controllers().iter::<gtk::glib::Object>() {
        let keys = controller.ok().and_downcast::<gtk::EventControllerKey>();
        if let Some(keys) = keys {
            let args: [&dyn ToValue; 3] = [&key, &0u32, &mods];
            keys.emit_by_name::<bool>("key-pressed", &args);
        }
    }
}

/// Right-clicks the first message of a peer's name in the text.
pub fn open_user_menu(root: &impl IsA<gtk::Widget>, nick: &str) {
    let Some(view) = find::<gtk::TextView>(root, &|t| t.is_mapped()) else {
        return;
    };
    let start = view.buffer().start_iter();
    let found = start.forward_search(&format!("{nick}:"), gtk::TextSearchFlags::TEXT_ONLY, None);
    if let Some((at, _)) = found {
        let place = view.iter_location(&at);
        let (x, y) =
            view.buffer_to_window_coords(gtk::TextWindowType::Widget, place.x(), place.y());
        press(&view, 3, f64::from(x + 4), f64::from(y + 4));
    }
}
