// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The menu a message's emotes and emoji are picked from. Only the rows in
//! view have widgets.
//!
//! A click inserts, with Shift the menu stays open, and a double click
//! sends. On the keyboard Enter inserts, Shift+Enter keeps it open and
//! Ctrl+Enter sends.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use strims_proto::chat::v1::emote_effect::Effect;
use strims_proto::chat::v1::{Emote, EmoteScale};

use super::emoji::{self, Emoji, TONES};
use super::prefs;
use crate::chat::Assets;
use crate::store::Store;
use crate::ui::emotes::Emotes;
use crate::ui::{self, Ctx};

const SIZE: (i32, i32) = (350, 420);
/// How soon the second click of a double click comes.
const DOUBLE_CLICK: Duration = Duration::from_millis(200);
/// How long pictures are drawn at a time, in microseconds, and the pause after.
const DRAWING: i64 = 20_000;
const PAUSE: Duration = Duration::from_millis(4);
/// The rows' width, and the heights of each kind.
const WIDTH: i32 = 288;
const HEADING: i32 = 30;
const EMOJI: i32 = 32;
const EMOTE: i32 = 40;
/// The space around an emote.
const PADDING: i32 = 8;
/// How far out of view rows are kept.
const MARGIN: f64 = 200.0;
/// The view's height before it has one.
const UNMEASURED: f64 = 400.0;

/// What the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Put it in the message; `keep` leaves the menu open.
    Insert { text: String, keep: bool },
    /// Send it alone.
    Send(String),
}

#[derive(Clone)]
enum Item {
    Emote(Rc<Emote>),
    Emoji(&'static Emoji),
}

impl Item {
    fn name(&self) -> &str {
        match self {
            Item::Emote(e) => &e.name,
            Item::Emoji(e) => e.name,
        }
    }

    /// What it is in a message.
    fn text(&self, tone: &str) -> String {
        match self {
            Item::Emote(e) => e.name.clone(),
            Item::Emoji(e) => e.in_tone(tone).into_owned(),
        }
    }
}

enum Row {
    Heading(&'static str),
    /// The items and their widths.
    Items(Vec<(Item, i32)>),
}

struct Placed {
    row: Row,
    y: i32,
    height: i32,
}

struct Section {
    key: &'static str,
    title: &'static str,
    /// Its heading's row.
    row: usize,
}

/// A button that opens the menu: a room's emotes, if it is for a room, and
/// the emoji.
pub fn button(
    ctx: &Ctx,
    room: Option<&Store<Assets>>,
    pick: impl Fn(Pick) + 'static,
) -> gtk::MenuButton {
    // The button is at the pane's edge.
    let popover = gtk::Popover::builder()
        .halign(gtk::Align::End)
        .has_arrow(false)
        .position(gtk::PositionType::Top)
        .css_classes(["emote-menu"])
        .build();
    popover.set_size_request(SIZE.0, SIZE.1);
    let name = if room.is_some() { "Emotes" } else { "Emoji" };
    let button = gtk::MenuButton::builder()
        .icon_name("face-smile-big-symbolic")
        .tooltip_text(name)
        .popover(&popover)
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    // Else it is named by all that is in the open menu.
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    let menu = Rc::new(RefCell::new(None::<Menu>));
    let pick: Rc<dyn Fn(Pick)> = Rc::new(pick);
    button.set_create_popup_func({
        let (ctx, room, menu) = (ctx.clone(), room.cloned(), menu.clone());
        let popover = popover.downgrade();
        move |_| {
            if let Some(popover) = popover.upgrade() {
                let new = Menu::new(&ctx, room.as_ref(), &popover, pick.clone());
                menu.replace(Some(new));
            }
        }
    });
    // Closed, it holds no pictures.
    popover.connect_closed(move |popover| {
        let (popover, menu) = (popover.clone(), menu.clone());
        glib::idle_add_local_once(move || {
            if popover.is_visible() {
                return;
            }
            let old = menu.take();
            if let Some(old) = old {
                old.settle_click();
                popover.set_child(gtk::Widget::NONE);
            }
        });
    });
    button
}

#[derive(Clone)]
struct Menu(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    room: Option<Store<Assets>>,
    pick: Rc<dyn Fn(Pick)>,
    popover: glib::WeakRef<gtk::Popover>,
    emotes: Emotes,
    /// The emotes whose pictures `emotes` has, and the places of others.
    decoded: RefCell<BTreeSet<u64>>,
    undrawn: RefCell<VecDeque<(glib::WeakRef<adw::Bin>, Rc<Emote>)>>,
    drawing: Cell<bool>,
    search: gtk::SearchEntry,
    tone_button: gtk::ToggleButton,
    tone_label: gtk::Label,
    nav: gtk::Box,
    scroll: gtk::ScrolledWindow,
    grid: gtk::Fixed,
    pages: gtk::Stack,
    footer: gtk::Box,
    rows: RefCell<Vec<Placed>>,
    sections: RefCell<Vec<Section>>,
    /// The widgets of the rows in view.
    shown: RefCell<BTreeMap<usize, gtk::Box>>,
    /// The row and the place in it that has the keyboard's focus.
    focused: Cell<Option<(usize, usize)>>,
    tone: RefCell<String>,
    pending: Cell<bool>,
    /// A click that may be the first of two, and whether the menu stays.
    click: RefCell<Option<(String, bool, glib::SourceId)>>,
}

impl Menu {
    fn new(
        ctx: &Ctx,
        room: Option<&Store<Assets>>,
        popover: &gtk::Popover,
        pick: Rc<dyn Fn(Pick)>,
    ) -> Menu {
        let find = if room.is_some() {
            "Find an emote"
        } else {
            "Find an emoji"
        };
        let search = gtk::SearchEntry::builder()
            .placeholder_text(find)
            .hexpand(true)
            .build();
        search.update_property(&[gtk::accessible::Property::Label(find)]);
        let tone_label = gtk::Label::new(None);
        let tone_face = gtk::Box::builder().spacing(4).build();
        tone_face.append(&tone_label);
        tone_face.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let tone_button = gtk::ToggleButton::builder()
            .child(&tone_face)
            .tooltip_text("Skin tone")
            .css_classes(["flat", "tone"])
            .build();
        let header = gtk::Box::builder().spacing(6).build();
        header.append(&search);
        header.append(&tone_button);
        let nav = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let grid = gtk::Fixed::new();
        // The view follows the focus itself, once the row is placed.
        let viewport = gtk::Viewport::builder()
            .scroll_to_focus(false)
            .child(&grid)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&viewport)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .build();
        let nothing = gtk::Label::builder()
            .label("Nothing matches")
            .css_classes(["muted"])
            .build();
        let pages = gtk::Stack::new();
        pages.add_named(&scroll, Some("grid"));
        pages.add_named(&nothing, Some("nothing"));
        let footer = gtk::Box::builder()
            .spacing(8)
            .css_classes(["preview"])
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&pages);
        body.append(&footer);
        let main = gtk::Box::builder().spacing(6).vexpand(true).build();
        main.append(&nav);
        main.append(&body);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&header);
        content.append(&main);

        let menu = Menu(Rc::new(Inner {
            ctx: ctx.clone(),
            room: room.cloned(),
            pick,
            popover: popover.downgrade(),
            emotes: Emotes::default(),
            decoded: RefCell::default(),
            undrawn: RefCell::default(),
            drawing: Cell::new(false),
            search,
            tone_button,
            tone_label,
            nav,
            scroll,
            grid,
            pages,
            footer,
            rows: RefCell::default(),
            sections: RefCell::default(),
            shown: RefCell::default(),
            focused: Cell::new(None),
            tone: RefCell::default(),
            pending: Cell::new(false),
            click: RefCell::default(),
        }));
        let over = menu.add_tones(&content);
        menu.connect(&content);
        menu.fill();
        popover.set_child(Some(&over));
        menu.0.search.grab_focus();
        menu
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    /// A callback on the menu while there is one.
    fn with(&self, f: impl Fn(&Menu) + 'static) -> impl Fn() + 'static {
        let weak = self.weak();
        move || {
            if let Some(menu) = weak.upgrade() {
                f(&Menu(menu));
            }
        }
    }

    fn connect(&self, content: &gtk::Box) {
        let inner = &self.0;
        let refill = self.with(Menu::fill);
        inner.search.connect_search_changed(move |_| refill());
        let first = self.with(|m| {
            if !m.0.search.text().is_empty()
                && let Some((row, at)) = m.step(None, 1)
            {
                m.pick_with_keys(row, at, gdk::ModifierType::empty());
            }
        });
        inner.search.connect_activate(move |_| first());
        let close = self.with(Menu::close);
        inner.search.connect_stop_search(move |_| close());
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let down = self.with(|m| m.focus(m.step(None, 1)));
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Down {
                down();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        inner.search.add_controller(keys);

        for (widget, pressed) in [
            (
                inner.grid.upcast_ref::<gtk::Widget>(),
                Menu::grid_key as fn(&Menu, gdk::Key, gdk::ModifierType) -> bool,
            ),
            (inner.nav.upcast_ref(), Menu::nav_key),
        ] {
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = self.weak();
            keys.connect_key_pressed(move |_, key, _, mods| {
                let used = weak.upgrade().is_some_and(|m| pressed(&Menu(m), key, mods));
                glib::Propagation::from(used)
            });
            widget.add_controller(keys);
        }

        let adjustment = inner.scroll.vadjustment();
        let place = Rc::new(self.with(Menu::queue_place));
        adjustment.connect_changed({
            let place = place.clone();
            move |_| place()
        });
        adjustment.connect_value_changed(move |_| place());

        // A room's new emotes, or a tone, picked here or on another device.
        if let Some(room) = &inner.room {
            let refill = self.with(|m| {
                m.0.emotes.clear();
                m.0.decoded.take();
                m.fill();
            });
            let refill = Rc::new(refill);
            let first = Cell::new(true);
            room.watch(content, move |_| {
                if first.replace(false) {
                    return;
                }
                let refill = refill.clone();
                glib::idle_add_local_once(move || refill());
            });
        }
        let weak = self.weak();
        let first = Cell::new(true);
        inner.ctx.chat.watch(content, move |settings| {
            let first = first.replace(false);
            let Some(menu) = weak.upgrade().map(Menu) else {
                return;
            };
            let tone = &settings.config.emoji_skin_tone;
            if *menu.0.tone.borrow() != *tone {
                menu.0.tone.replace(tone.clone());
                menu.draw_tone();
                if !first {
                    glib::idle_add_local_once(move || menu.fill());
                }
            }
        });
    }

    fn close(&self) {
        if let Some(popover) = self.0.popover.upgrade() {
            popover.popdown();
        }
    }

    // The skin tones.

    /// Puts the list of tones over the menu's `content`, under its button. A
    /// popover's would leave the menu open to presses beside it.
    fn add_tones(&self, content: &gtk::Box) -> gtk::Overlay {
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .visible(false)
            .css_classes(["tones"])
            .build();
        let button = &self.0.tone_button;
        for (tone, name) in TONES {
            let choice = gtk::Button::builder()
                .label(format!("👋{tone}"))
                .tooltip_text(name)
                .css_classes(["flat", "tone"])
                .build();
            choice.update_property(&[gtk::accessible::Property::Label(name)]);
            let (ctx, button) = (self.0.ctx.clone(), button.downgrade());
            choice.connect_clicked(move |_| {
                if let Some(button) = button.upgrade() {
                    button.grab_focus();
                    button.set_active(false);
                }
                prefs::save(&ctx, |c| tone.clone_into(&mut c.emoji_skin_tone));
            });
            list.append(&choice);
        }
        button.update_state(&[gtk::accessible::State::Expanded(Some(false))]);
        button.connect_toggled({
            let list = list.clone();
            move |button| {
                let open = button.is_active();
                list.set_margin_top(button.height());
                list.set_visible(open);
                button.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
                if open {
                    list.child_focus(gtk::DirectionType::TabForward);
                }
            }
        });

        let over = gtk::Overlay::builder().child(content).build();
        over.add_overlay(&list);
        let press = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        press.connect_pressed({
            let button = button.downgrade();
            move |press, _, x, y| {
                let (Some(over), Some(button)) = (press.widget(), button.upgrade()) else {
                    return;
                };
                let at = over.pick(x, y, gtk::PickFlags::DEFAULT);
                let within =
                    |w: &gtk::Widget| at.as_ref().is_some_and(|at| at == w || at.is_ancestor(w));
                if !within(list.upcast_ref()) && !within(button.upcast_ref()) {
                    button.set_active(false);
                }
            }
        });
        over.add_controller(press);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let button = button.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let open = button.upgrade().filter(|b| b.is_active());
            if let Some(button) = open.filter(|_| key == gdk::Key::Escape) {
                button.grab_focus();
                button.set_active(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        over.add_controller(keys);
        self.draw_tone();
        over
    }

    fn draw_tone(&self) {
        let tone = self.0.tone.borrow();
        let known = TONES.iter().find(|(t, _)| *t == tone.as_str());
        let (tone, name) = known.copied().unwrap_or_default();
        self.0.tone_label.set_label(&format!("👋{tone}"));
        let label = format!("Skin tone: {name}");
        self.0
            .tone_button
            .update_property(&[gtk::accessible::Property::Label(&label)]);
    }

    // The rows.

    /// Lays out what the search finds.
    fn fill(&self) {
        let inner = &self.0;
        for (_, row) in inner.shown.take() {
            inner.grid.remove(&row);
        }
        inner.focused.set(None);
        let query = inner.search.text().trim().to_lowercase();
        let mut rows = Vec::new();
        let mut sections = Vec::new();
        let mut y = 0;
        let mut add = |row: Row, height: i32| {
            rows.push(Placed { row, y, height });
            y += height;
            rows.len() - 1
        };
        if let Some(room) = &inner.room {
            let assets = room.get();
            let emotes: Vec<(Item, i32)> = assets
                .sorted()
                .into_iter()
                .filter(|e| {
                    let mut words = std::iter::once(&e.name).chain(&e.labels);
                    words.any(|w| w.to_lowercase().contains(&query))
                })
                .map(|e| (Item::Emote(Rc::new(e.clone())), self.emote_width(e)))
                .collect();
            if !emotes.is_empty() {
                let (key, title) = ("emotes", "emotes");
                let row = add(Row::Heading(title), HEADING);
                sections.push(Section { key, title, row });
                for row in wrap(emotes, WIDTH) {
                    add(Row::Items(row), EMOTE);
                }
            }
        }
        for group in emoji::groups() {
            let emoji: Vec<(Item, i32)> = group
                .emoji
                .iter()
                .filter(|e| query.is_empty() || e.matches(&query))
                .map(|e| (Item::Emoji(e), EMOJI))
                .collect();
            if emoji.is_empty() {
                continue;
            }
            let (key, title) = (group.key, group.title);
            let row = add(Row::Heading(title), HEADING);
            sections.push(Section { key, title, row });
            for row in wrap(emoji, WIDTH) {
                add(Row::Items(row), EMOJI);
            }
        }
        inner.grid.set_size_request(WIDTH, y);
        inner
            .pages
            .set_visible_child_name(if rows.is_empty() { "nothing" } else { "grid" });
        inner.rows.replace(rows);
        inner.sections.replace(sections);
        self.draw_nav();
        self.preview(None);
        inner.scroll.vadjustment().set_value(0.0);
        self.place();
    }

    /// An emote's width in its row: its picture's, `EMOJI` high at most.
    fn emote_width(&self, e: &Emote) -> i32 {
        let scale = |s: EmoteScale| match s {
            EmoteScale::EmoteScale1x => 1,
            EmoteScale::EmoteScale2x => 2,
            EmoteScale::EmoteScale4x => 4,
        };
        let frames = e.effects.iter().find_map(|e| match &e.effect {
            Some(Effect::SpriteAnimation(a)) => Some(a.frame_count.max(1)),
            _ => None,
        });
        let said = e
            .images
            .iter()
            .max_by_key(|i| scale(i.scale()))
            .filter(|i| i.width > 0 && i.height > 0)
            .map(|i| {
                let (w, h) = (i.width / frames.unwrap_or(1), i.height);
                (w / scale(i.scale()), h / scale(i.scale()))
            });
        let (w, h) = match said {
            Some((w, h)) => (f64::from(w), f64::from(h)),
            // Some don't say.
            None => self.0.emotes.get(e, true).map_or((64.0, 16.0), |s| {
                (
                    f64::from(s.intrinsic_width()),
                    f64::from(s.intrinsic_height()),
                )
            }),
        };
        let shrink = (f64::from(EMOJI) / h.max(1.0)).min(1.0);
        #[allow(clippy::cast_possible_truncation)]
        let w = (w * shrink).ceil().min(f64::from(WIDTH - PADDING)) as i32;
        w.max(EMOJI - PADDING) + PADDING
    }

    fn queue_place(&self) {
        if self.0.pending.replace(true) {
            return;
        }
        let place = self.with(|m| {
            m.0.pending.set(false);
            m.place();
        });
        // Before the next frame, and not while this one is laid out.
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            place();
            glib::ControlFlow::Break
        });
    }

    /// Gives the rows in view their widgets, and takes the others'.
    fn place(&self) {
        let inner = &self.0;
        let a = inner.scroll.vadjustment();
        let page = if a.page_size() > 0.0 {
            a.page_size()
        } else {
            UNMEASURED
        };
        let (from, to) = (a.value() - MARGIN, a.value() + page + MARGIN);
        let rows = inner.rows.borrow();
        let near = |r: &Placed| f64::from(r.y + r.height) >= from && f64::from(r.y) <= to;
        // The focus stays where it is as its row leaves the view.
        let focused = inner.focused.get().map(|(row, _)| row);
        let mut shown = inner.shown.borrow_mut();
        shown.retain(|&at, widget| {
            let keep = rows.get(at).is_some_and(near) || focused == Some(at);
            if !keep {
                inner.grid.remove(widget);
            }
            keep
        });
        let first = rows.partition_point(|r| f64::from(r.y + r.height) < from);
        let in_view = rows.iter().enumerate().skip(first);
        let in_view = in_view.take_while(|(_, r)| near(r)).map(|(at, _)| at);
        for at in in_view.chain(focused) {
            if let Some(row) = rows.get(at) {
                shown.entry(at).or_insert_with(|| {
                    let widget = self.draw_row(at, row);
                    inner.grid.put(&widget, 0.0, f64::from(row.y));
                    widget
                });
            }
        }
        drop(shown);
        drop(rows);
        self.mark_section();
    }

    fn draw_row(&self, at: usize, row: &Placed) -> gtk::Box {
        let widget = gtk::Box::builder().height_request(row.height).build();
        match &row.row {
            Row::Heading(title) => widget.append(
                &gtk::Label::builder()
                    .label(title.to_uppercase())
                    .css_classes(["heading", "muted"])
                    .valign(gtk::Align::End)
                    .margin_bottom(4)
                    .margin_start(4)
                    .accessible_role(gtk::AccessibleRole::Heading)
                    .build(),
            ),
            Row::Items(items) => {
                for (i, (item, width)) in items.iter().enumerate() {
                    let cell = self.draw_cell(item, (at, i));
                    cell.set_size_request(*width, row.height);
                    widget.append(&cell);
                }
            }
        }
        widget
    }

    fn draw_cell(&self, item: &Item, at: (usize, usize)) -> gtk::Button {
        let cell = gtk::Button::builder()
            .child(&self.face(item))
            .css_classes(["flat", "cell"])
            .build();
        cell.update_property(&[gtk::accessible::Property::Label(item.name())]);
        let weak = self.weak();
        cell.connect_clicked({
            let item = item.clone();
            move |cell| {
                if let Some(menu) = weak.upgrade().map(Menu) {
                    let seat = cell.display().default_seat();
                    let shift = seat.and_then(|s| s.keyboard()).is_some_and(|k| {
                        k.modifier_state().contains(gdk::ModifierType::SHIFT_MASK)
                    });
                    let text = item.text(&menu.0.tone.borrow());
                    menu.click(text, shift);
                }
            }
        });
        let motion = gtk::EventControllerMotion::new();
        let hover = Rc::new(self.with({
            let item = item.clone();
            move |m| m.preview(Some(&item))
        }));
        motion.connect_enter({
            let hover = hover.clone();
            move |_, _, _| hover()
        });
        cell.add_controller(motion);
        let focus = gtk::EventControllerFocus::new();
        let focused = self.with(move |m| m.0.focused.set(Some(at)));
        focus.connect_enter(move |_| {
            focused();
            hover();
        });
        let left = self.with(move |m| {
            if m.0.focused.get() == Some(at) {
                m.0.focused.set(None);
            }
        });
        focus.connect_leave(move |_| left());
        cell.add_controller(focus);
        cell
    }

    fn face(&self, item: &Item) -> gtk::Widget {
        match item {
            Item::Emote(e) => {
                let face = adw::Bin::new();
                if self.0.decoded.borrow().contains(&e.id) {
                    self.draw_emote(&face, e);
                } else {
                    self.0
                        .undrawn
                        .borrow_mut()
                        .push_back((face.downgrade(), e.clone()));
                    self.queue_draw();
                }
                face.upcast()
            }
            Item::Emoji(e) => gtk::Label::builder()
                .label(e.in_tone(&self.0.tone.borrow()))
                .css_classes(["emoji"])
                .build()
                .upcast(),
        }
    }

    fn draw_emote(&self, face: &adw::Bin, e: &Emote) {
        self.0.decoded.borrow_mut().insert(e.id);
        let Some(sprite) = self.0.emotes.get(e, true) else {
            return face.set_child(Some(&ui::line(&e.name, &[])));
        };
        sprite.play();
        let height = sprite.intrinsic_height().min(EMOJI);
        let picture = gtk::Picture::builder()
            .paintable(&sprite)
            .height_request(height)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        face.set_child(Some(&picture));
    }

    /// Decodes a few pictures at a time, with room for a frame between: a view
    /// of them takes a second.
    fn queue_draw(&self) {
        if self.0.drawing.replace(true) {
            return;
        }
        let weak = self.weak();
        glib::spawn_future_local(async move {
            loop {
                // An idle callback would wait for the animations to end.
                glib::timeout_future(PAUSE).await;
                let Some(menu) = weak.upgrade().map(Menu) else {
                    return;
                };
                let end = glib::monotonic_time() + DRAWING;
                while glib::monotonic_time() < end {
                    let next = menu.0.undrawn.borrow_mut().pop_front();
                    let Some((face, e)) = next else {
                        menu.0.drawing.set(false);
                        return;
                    };
                    // Those that left the view are passed over.
                    if let Some(face) = face.upgrade() {
                        menu.draw_emote(&face, &e);
                    }
                }
            }
        });
    }

    /// Shows an item in the footer.
    fn preview(&self, item: Option<&Item>) {
        ui::clear(&self.0.footer);
        let Some(item) = item else { return };
        let face = self.face(item);
        face.set_size_request(EMOTE, EMOTE);
        face.set_halign(gtk::Align::Start);
        self.0.footer.append(&face);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        // Cut to the room there is: a long one would widen the menu.
        let line = |t: &str, classes: &[&str]| {
            let line = ui::line(t, classes);
            line.set_max_width_chars(1);
            line
        };
        text.append(&line(item.name(), &[]));
        if let Item::Emote(e) = item
            && let Some(by) = e.contributor.as_ref().filter(|c| !c.name.is_empty())
        {
            text.append(&line(&format!("by {}", by.name), &["muted", "caption"]));
        }
        self.0.footer.append(&text);
    }

    // The sections' icons.

    fn draw_nav(&self) {
        ui::clear(&self.0.nav);
        for (i, section) in self.0.sections.borrow().iter().enumerate() {
            let icon = match section.key {
                "emotes" => "face-laugh-symbolic",
                "smileys-emotion" => "emoji-people-symbolic",
                "people-body" => "emoji-body-symbolic",
                "animals-nature" => "emoji-nature-symbolic",
                "food-drink" => "emoji-food-symbolic",
                "travel-places" => "emoji-travel-symbolic",
                "activities" => "emoji-activities-symbolic",
                "objects" => "emoji-objects-symbolic",
                "symbols" => "emoji-symbols-symbolic",
                "flags" => "emoji-flags-symbolic",
                _ => "dialog-question-symbolic",
            };
            let mut title = section.title.to_owned();
            if let Some(first) = title.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            let button = ui::icon_button(icon, &title);
            let go = self.with(move |m| m.go_to(i));
            button.connect_clicked(move |_| go());
            self.0.nav.append(&button);
        }
    }

    /// Scrolls to a section.
    fn go_to(&self, section: usize) {
        let row = self.0.sections.borrow().get(section).map(|s| s.row);
        let y = row.and_then(|row| self.0.rows.borrow().get(row).map(|r| r.y));
        if let Some(y) = y {
            self.0.scroll.vadjustment().set_value(f64::from(y));
            self.place();
        }
    }

    /// The section at the top of the view.
    fn section(&self) -> usize {
        let top = self.0.scroll.vadjustment().value() + 1.0;
        let (sections, rows) = (self.0.sections.borrow(), self.0.rows.borrow());
        let above = |s: &Section| rows.get(s.row).is_some_and(|r| f64::from(r.y) <= top);
        sections.partition_point(above).saturating_sub(1)
    }

    fn mark_section(&self) {
        let current = self.section();
        let buttons = std::iter::successors(self.0.nav.first_child(), WidgetExt::next_sibling);
        for (i, button) in buttons.enumerate() {
            let on = i == current;
            if on {
                button.add_css_class("current");
            } else {
                button.remove_css_class("current");
            }
            button.update_state(&[gtk::accessible::State::Selected(Some(on))]);
        }
    }

    // The keyboard.

    fn nav_key(&self, key: gdk::Key, _: gdk::ModifierType) -> bool {
        let focused = std::iter::successors(self.0.nav.first_child(), WidgetExt::next_sibling)
            .position(|b| b.has_focus());
        let Some(at) = focused else { return false };
        match key {
            gdk::Key::Up | gdk::Key::Down => {
                let to = if key == gdk::Key::Up {
                    at.checked_sub(1)
                } else {
                    Some(at + 1)
                };
                self.focus_nav(to);
            }
            gdk::Key::Right | gdk::Key::Tab => {
                let row = self.0.sections.borrow().get(at).map(|s| s.row);
                self.focus(row.and_then(|row| self.step(Some((row, 0)), 1)));
            }
            gdk::Key::ISO_Left_Tab => {
                self.0.tone_button.grab_focus();
            }
            _ => return false,
        }
        true
    }

    fn focus_nav(&self, at: Option<usize>) {
        let mut buttons = std::iter::successors(self.0.nav.first_child(), WidgetExt::next_sibling);
        if let Some(at) = at
            && let Some(button) = buttons.nth(at)
        {
            self.go_to(at);
            button.grab_focus();
        }
    }

    fn grid_key(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let Some((row, at)) = self.0.focused.get() else {
            return false;
        };
        let here = Some((row, at));
        #[allow(clippy::cast_possible_truncation)]
        let page = (self.0.scroll.vadjustment().page_size() as i32 / EMOTE).max(1);
        let to = match key {
            gdk::Key::Left => self.step(here, -1),
            gdk::Key::Right => self.step(here, 1),
            gdk::Key::Home => self.step(None, 1),
            gdk::Key::End => self.step(None, -1),
            gdk::Key::Down => self.climb((row, at), 1),
            gdk::Key::Page_Down => self.climb((row, at), page),
            gdk::Key::Page_Up => self.climb((row, at), -page),
            gdk::Key::Up => {
                let to = self.climb((row, at), -1);
                if to == here {
                    self.0.search.grab_focus();
                    return true;
                }
                to
            }
            gdk::Key::Tab => {
                self.0.search.grab_focus();
                return true;
            }
            gdk::Key::ISO_Left_Tab => {
                self.focus_nav(Some(self.section()));
                return true;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                self.pick_with_keys(row, at, mods);
                return true;
            }
            _ => return false,
        };
        self.focus(to);
        true
    }

    /// The item after a place, or before it; from no place, the first or
    /// the last.
    fn step(&self, from: Option<(usize, usize)>, by: i32) -> Option<(usize, usize)> {
        let rows = self.0.rows.borrow();
        let items = |row: usize| match rows.get(row).map(|r| &r.row) {
            Some(Row::Items(items)) => items.len(),
            _ => 0,
        };
        if by > 0 {
            let (row, at) = from.map_or((0, 0), |(row, at)| {
                // A heading has none to pass.
                (row, if items(row) == 0 { 0 } else { at + 1 })
            });
            if at < items(row) {
                return Some((row, at));
            }
            (row + 1..rows.len())
                .find(|&r| items(r) > 0)
                .map(|r| (r, 0))
        } else {
            let (row, at) = from.unwrap_or((rows.len(), 0));
            if at > 0 {
                return Some((row, at - 1));
            }
            let row = (0..row).rev().find(|&r| items(r) > 0)?;
            Some((row, items(row) - 1))
        }
    }

    /// The item `by` rows of items below a place, or above it: the nearest
    /// across, in the last row that way if there are fewer.
    fn climb(&self, (row, at): (usize, usize), by: i32) -> Option<(usize, usize)> {
        let rows = self.0.rows.borrow();
        let items = |row: usize| match rows.get(row).map(|r| &r.row) {
            Some(Row::Items(items)) => Some(items),
            _ => None,
        };
        let middles = |items: &[(Item, i32)]| -> Vec<i32> {
            let mut x = 0;
            items
                .iter()
                .map(|(_, w)| {
                    x += w;
                    x - w / 2
                })
                .collect()
        };
        let x = *middles(items(row)?).get(at)?;
        let count = usize::try_from(by.unsigned_abs()).unwrap_or(1);
        let full = |r: &usize| items(*r).is_some();
        let to = if by > 0 {
            (row + 1..rows.len()).filter(full).take(count).last()
        } else {
            (0..row).rev().filter(full).take(count).last()
        }
        .unwrap_or(row);
        let across = middles(items(to)?);
        let near = (0..across.len()).min_by_key(|&i| across.get(i).map(|m| (m - x).abs()));
        Some((to, near?))
    }

    /// Scrolls to an item, and gives it the focus.
    fn focus(&self, to: Option<(usize, usize)>) {
        let Some((row, at)) = to else { return };
        let a = self.0.scroll.vadjustment();
        let bounds = {
            let rows = self.0.rows.borrow();
            let Some(r) = rows.get(row) else { return };
            // Its heading shows too.
            let above = row.checked_sub(1).and_then(|h| rows.get(h));
            let top = above
                .filter(|h| matches!(h.row, Row::Heading(_)))
                .map_or(r.y, |h| h.y);
            (f64::from(top), f64::from(r.y + r.height))
        };
        if a.page_size() > 0.0 {
            a.clamp_page(bounds.0, bounds.1);
        }
        self.0.focused.set(Some((row, at)));
        self.place();
        let cell = {
            let shown = self.0.shown.borrow();
            let mut cells = std::iter::successors(
                shown.get(&row).and_then(WidgetExt::first_child),
                WidgetExt::next_sibling,
            );
            cells.nth(at)
        };
        if let Some(cell) = cell {
            cell.grab_focus();
        }
    }

    // Picking.

    fn pick_with_keys(&self, row: usize, at: usize, mods: gdk::ModifierType) {
        let text = match self.0.rows.borrow().get(row).map(|r| &r.row) {
            Some(Row::Items(items)) => items.get(at).map(|(i, _)| i.text(&self.0.tone.borrow())),
            _ => None,
        };
        let Some(text) = text else { return };
        if mods.contains(gdk::ModifierType::CONTROL_MASK) {
            self.done(Pick::Send(text));
        } else {
            let keep = mods.contains(gdk::ModifierType::SHIFT_MASK);
            self.done(Pick::Insert { text, keep });
        }
    }

    /// Inserts what was clicked, unless a second click has it sent.
    fn click(&self, text: String, keep: bool) {
        let first = self.0.click.take();
        if let Some((before, _, timer)) = first {
            timer.remove();
            if before == text {
                return self.done(Pick::Send(text));
            }
            let pick = Pick::Insert {
                text: before,
                keep: true,
            };
            self.done(pick);
        }
        let weak = self.weak();
        let timer = glib::timeout_add_local_once(DOUBLE_CLICK, move || {
            if let Some(menu) = weak.upgrade().map(Menu) {
                let first = menu.0.click.take();
                if let Some((text, keep, _)) = first {
                    menu.done(Pick::Insert { text, keep });
                }
            }
        });
        self.0.click.replace(Some((text, keep, timer)));
    }

    /// Inserts what was clicked just before the menu closed.
    fn settle_click(&self) {
        let first = self.0.click.take();
        if let Some((text, _, timer)) = first {
            timer.remove();
            (self.0.pick)(Pick::Insert { text, keep: false });
        }
    }

    fn done(&self, pick: Pick) {
        if !matches!(pick, Pick::Insert { keep: true, .. }) {
            self.close();
        }
        (self.0.pick)(pick);
    }
}

/// Fills rows `width` wide.
fn wrap<T>(items: Vec<(T, i32)>, width: i32) -> Vec<Vec<(T, i32)>> {
    let mut rows: Vec<Vec<(T, i32)>> = Vec::new();
    let mut used = width;
    for (item, w) in items {
        if used + w > width {
            rows.push(Vec::new());
            used = 0;
        }
        used += w;
        if let Some(row) = rows.last_mut() {
            row.push((item, w));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fill() {
        let rows = |widths: &[i32]| -> Vec<usize> {
            let items = widths.iter().map(|&w| ((), w)).collect();
            wrap(items, 10).iter().map(Vec::len).collect()
        };
        assert_eq!(rows(&[]), [0; 0]);
        assert_eq!(rows(&[5, 5, 1]), [2, 1]);
        assert_eq!(rows(&[12, 3]), [1, 1], "too wide for any row");
    }
}
