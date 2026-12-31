// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The message entry, with completions as the user types and a menu of
//! emotes and emoji.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::emote_menu::{self, Pick};
use crate::chat::{Assets, Completion, complete};
use crate::store::Store;
use crate::ui::emotes::Room;
use crate::ui::{self, Ctx};

const MAX_COMPLETIONS: usize = 8;
/// The sent messages the up arrow brings back.
const MAX_HISTORY: usize = 50;

/// The composer. Clones share it.
#[derive(Clone)]
pub struct Composer(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    assets: Store<Assets>,
    nicks: Store<Vec<String>>,
    /// The thread is a room: it has commands and emotes.
    room: bool,
    root: gtk::Box,
    entry: gtk::Entry,
    popover: gtk::Popover,
    list: gtk::ListBox,
    found: RefCell<Vec<Completion>>,
    /// The text changes under the composer's own hand.
    editing: Cell<bool>,
    history: RefCell<Vec<String>>,
    at: Cell<Option<usize>>,
    send: RefCell<Option<Rc<dyn Fn(String)>>>,
}

impl Composer {
    pub fn new(
        ctx: &Ctx,
        assets: &Store<Assets>,
        nicks: &Store<Vec<String>>,
        room: Option<&Room>,
    ) -> Composer {
        let entry = gtk::Entry::builder()
            .placeholder_text("Write a message…")
            .hexpand(true)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Message")]);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.add_css_class("composer");
        root.append(&entry);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .can_focus(false)
            .css_classes(["completions"])
            .build();
        // It never takes the focus from the entry.
        let popover = gtk::Popover::builder()
            .child(&list)
            .autohide(false)
            .can_focus(false)
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .halign(gtk::Align::Start)
            .build();
        popover.set_parent(&entry);
        entry.connect_destroy({
            let popover = popover.clone();
            move |_| popover.unparent()
        });
        let composer = Composer(Rc::new(Inner {
            ctx: ctx.clone(),
            assets: assets.clone(),
            nicks: nicks.clone(),
            room: room.is_some(),
            root,
            entry,
            popover,
            list,
            found: RefCell::default(),
            editing: Cell::new(false),
            history: RefCell::default(),
            at: Cell::new(None),
            send: RefCell::default(),
        }));
        let weak = Rc::downgrade(&composer.0);
        let button = emote_menu::button(ctx, room.map(|room| (assets, room)), move |pick| {
            if let Some(inner) = weak.upgrade() {
                Composer(inner).picked(pick);
            }
        });
        composer.0.root.append(&button);
        composer.connect();
        composer
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    pub fn on_send(&self, f: impl Fn(String) + 'static) {
        self.0.send.replace(Some(Rc::new(f)));
    }

    /// Adds a word at the caret, spaced from those around it.
    pub fn insert(&self, word: &str) {
        self.put(word);
        let entry = &self.0.entry;
        let at = entry.position();
        entry.grab_focus_without_selecting();
        entry.set_position(at);
    }

    fn put(&self, word: &str) {
        let entry = &self.0.entry;
        let mut at = entry.position();
        let before = entry.chars(0, at);
        let space = if before.is_empty() || before.ends_with(' ') {
            ""
        } else {
            " "
        };
        self.0.editing.set(true);
        entry.insert_text(&format!("{space}{word} "), &mut at);
        self.0.editing.set(false);
        entry.set_position(at);
    }

    fn connect(&self) {
        let entry = &self.0.entry;
        let weak = Rc::downgrade(&self.0);
        let with = move |f: &dyn Fn(Composer)| {
            if let Some(inner) = weak.upgrade() {
                f(Composer(inner));
            }
        };
        entry.connect_changed({
            let with = with.clone();
            move |_| with(&|c| c.search())
        });
        entry.connect_activate({
            let with = with.clone();
            move |_| with(&|c| c.submit())
        });
        self.0.list.connect_row_activated({
            let with = with.clone();
            move |_, row| with(&|c| c.accept(row.index()))
        });
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave({
            let with = with.clone();
            move |_| with(&|c| c.0.popover.popdown())
        });
        entry.add_controller(focus);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(inner) => Composer(inner).key(key),
            None => glib::Propagation::Proceed,
        });
        entry.add_controller(keys);
    }

    fn key(&self, key: gdk::Key) -> glib::Propagation {
        let list = &self.0.list;
        if self.0.popover.is_visible() {
            let count = i32::try_from(self.0.found.borrow().len()).unwrap_or(0);
            let at = list.selected_row().map_or(0, |r| r.index());
            let to = match key {
                gdk::Key::Down => (at + 1) % count.max(1),
                gdk::Key::Up => (at + count - 1) % count.max(1),
                gdk::Key::Tab => {
                    self.accept(at);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Escape => {
                    self.0.popover.popdown();
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            };
            list.select_row(list.row_at_index(to).as_ref());
            return glib::Propagation::Stop;
        }
        let history = self.0.history.borrow();
        let to = match (key, self.0.at.get()) {
            (gdk::Key::Up, None) if self.0.entry.text().is_empty() => history.len().checked_sub(1),
            (gdk::Key::Up, Some(at)) => Some(at.saturating_sub(1)),
            (gdk::Key::Down, Some(at)) => Some(at + 1),
            _ => return glib::Propagation::Proceed,
        };
        let Some(to) = to else {
            return glib::Propagation::Proceed;
        };
        let text = history.get(to).cloned();
        drop(history);
        self.0.editing.set(true);
        self.0.entry.set_text(text.as_deref().unwrap_or_default());
        self.0.editing.set(false);
        self.0.at.set(text.is_some().then_some(to));
        self.0.entry.set_position(-1);
        glib::Propagation::Stop
    }

    /// The word that ends at the caret, and where it starts.
    fn word(&self) -> (String, i32) {
        let before = self.0.entry.chars(0, self.0.entry.position());
        let word = before.rsplit(' ').next().unwrap_or_default().to_owned();
        let len = i32::try_from(word.chars().count()).unwrap_or(0);
        (word, self.0.entry.position() - len)
    }

    fn search(&self) {
        // The caret moves after the text changes.
        let weak = Rc::downgrade(&self.0);
        if self.0.editing.get() {
            return self.0.popover.popdown();
        }
        self.0.at.set(None);
        glib::idle_add_local_once(move || {
            if let Some(inner) = weak.upgrade() {
                Composer(inner).show_found();
            }
        });
    }

    fn show_found(&self) {
        let (word, start) = self.word();
        let on = self.0.ctx.chat.get().config.autocomplete_helper;
        let found = if on && !word.is_empty() && self.0.entry.has_focus_within() {
            complete(
                &word,
                self.0.room && start == 0,
                &self.0.assets.get(),
                &self.0.nicks.get(),
                MAX_COMPLETIONS,
            )
        } else {
            Vec::new()
        };
        // Nothing to add to a word that is whole.
        let whole = matches!(found.as_slice(), [c] if c.text == word);
        if found.is_empty() || whole {
            self.0.found.take();
            return self.0.popover.popdown();
        }
        ui::clear_list(&self.0.list);
        for c in &found {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.append(&gtk::Label::new(Some(&c.text)));
            row.append(
                &gtk::Label::builder()
                    .label(&c.detail)
                    .css_classes(["muted"])
                    .hexpand(true)
                    .halign(gtk::Align::End)
                    .build(),
            );
            self.0.list.append(&row);
        }
        self.0.found.replace(found);
        self.0.list.select_row(self.0.list.row_at_index(0).as_ref());
        self.0.popover.popup();
    }

    fn accept(&self, index: i32) {
        let found = self.0.found.borrow();
        let Some(c) = usize::try_from(index)
            .ok()
            .and_then(|i| found.get(i))
            .cloned()
        else {
            return;
        };
        drop(found);
        let (_, start) = self.word();
        let entry = &self.0.entry;
        self.0.editing.set(true);
        entry.delete_text(start, entry.position());
        let mut at = start;
        entry.insert_text(&format!("{} ", c.text), &mut at);
        entry.set_position(at);
        self.0.editing.set(false);
        self.0.popover.popdown();
    }

    fn submit(&self) {
        let body = self.0.entry.text().trim().to_owned();
        if body.is_empty() {
            return;
        }
        self.0.entry.set_text("");
        self.0.popover.popdown();
        {
            let mut history = self.0.history.borrow_mut();
            history.push(body.clone());
            if history.len() > MAX_HISTORY {
                history.remove(0);
            }
        }
        let send = self.0.send.borrow().clone();
        if let Some(send) = send {
            send(body);
        }
    }

    fn picked(&self, pick: Pick) {
        match pick {
            // The menu has the focus while it is open.
            Pick::Insert { text, keep: true } => self.put(&text),
            Pick::Insert { text, keep: false } => self.insert(&text),
            Pick::Send(text) => {
                let send = self.0.send.borrow().clone();
                if let Some(send) = send {
                    send(text);
                }
                self.0.entry.grab_focus_without_selecting();
            }
        }
    }
}

trait FocusWithin {
    fn has_focus_within(&self) -> bool;
}

impl FocusWithin for gtk::Entry {
    /// Whether the entry's text has the focus: the entry itself never does.
    fn has_focus_within(&self) -> bool {
        self.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
    }
}
