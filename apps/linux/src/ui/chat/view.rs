// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A thread's messages in one text view: they select, copy and read out as
//! text, emotes included.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::chat::v1::message::DirectoryRef;
use strims_proto::chat::v1::ui_config::UserPresenceIndicator;
use strims_proto::chat::v1::{Message, MessageState};

use crate::chat::{Assets, Change, Messages, Settings, can_combo, combo};
use crate::format::{self, Content, Span};
use crate::store::Store;
use crate::ui::emotes::Emotes;
use crate::ui::{self, Ctx};

/// How near the end counts as reading the newest message, in pixels.
const END_SLACK: f64 = 24.0;
/// The colors the user menu tags a peer with.
const TAG_COLORS: [&str; 6] = ["red", "orange", "green", "purple", "blue", "yellow"];

/// A peer named in the thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub peer_key: Vec<u8>,
    pub nick: String,
}

/// What the user asked for in the messages.
#[derive(Clone, Debug)]
pub enum Action {
    Send(String),
    Mention(String),
    Copy(String),
    Whisper(Who),
    Watch(DirectoryRef),
    Highlight(Who, bool),
    Ignore(Who, bool),
    Tag(Who, Option<String>),
}

/// What a tagged range of the text does when clicked.
#[derive(Clone)]
enum Target {
    Peer {
        who: Who,
        viewed: Option<DirectoryRef>,
    },
    Link(String),
    Spoiler,
    Emote(String),
    Combo(String),
}

/// The messages of a thread. Clones share it.
#[derive(Clone)]
pub struct ChatView(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    assets: Store<Assets>,
    emotes: Emotes,
    root: gtk::Overlay,
    text: gtk::TextView,
    buffer: gtk::TextBuffer,
    messages: RefCell<Messages>,
    /// The whispers' delivery states, in the messages' order; empty in a
    /// room.
    states: RefCell<Vec<MessageState>>,
    /// Where each message starts in the buffer.
    marks: RefCell<VecDeque<gtk::TextMark>>,
    /// The clickable ranges' tags, by name. A message's go with it.
    targets: RefCell<BTreeMap<String, Target>>,
    next: Cell<u64>,
    /// The peers whose messages stand out; the others' fade.
    selected: RefCell<BTreeSet<Vec<u8>>>,
    at_end: Cell<bool>,
    redraw: Cell<bool>,
    action: RefCell<Option<Rc<dyn Fn(Action)>>>,
}

impl ChatView {
    pub fn new(ctx: &Ctx, assets: &Store<Assets>) -> ChatView {
        let buffer = gtk::TextBuffer::new(None);
        let text = gtk::TextView::builder()
            .buffer(&buffer)
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(8)
            .right_margin(12)
            .top_margin(6)
            .bottom_margin(6)
            .has_tooltip(true)
            .build();
        text.update_property(&[gtk::accessible::Property::Label("Messages")]);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let resume = gtk::Button::builder()
            .label("Jump to newest")
            .css_classes(["osd", "pill"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(8)
            .visible(false)
            .build();
        let root = gtk::Overlay::builder().child(&scroll).build();
        root.add_overlay(&resume);

        let view = ChatView(Rc::new(Inner {
            ctx: ctx.clone(),
            assets: assets.clone(),
            emotes: Emotes::default(),
            root,
            text,
            buffer,
            messages: RefCell::default(),
            states: RefCell::default(),
            marks: RefCell::default(),
            targets: RefCell::default(),
            next: Cell::new(0),
            selected: RefCell::default(),
            at_end: Cell::new(true),
            redraw: Cell::new(false),
            action: RefCell::default(),
        }));
        view.make_tags();
        view.follow_end(&scroll, &resume);
        view.connect_input();
        let inner = &view.0;
        for watch in [0, 1] {
            let weak = Rc::downgrade(inner);
            let redraw = move || {
                if let Some(inner) = weak.upgrade() {
                    ChatView(inner).queue_redraw();
                }
            };
            if watch == 0 {
                inner.assets.watch(&inner.root, move |_| redraw());
            } else {
                inner.ctx.chat.watch(&inner.root, move |_| redraw());
            }
        }
        let weak = Rc::downgrade(inner);
        let dark = adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(inner) = weak.upgrade() {
                ChatView(inner).color_tags();
            }
        });
        let dark = RefCell::new(Some(dark));
        inner.root.connect_destroy(move |_| {
            if let Some(id) = dark.take() {
                adw::StyleManager::default().disconnect(id);
            }
        });
        view
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    pub fn emotes(&self) -> &Emotes {
        &self.0.emotes
    }

    /// The text as drawn, emotes as the object replacement character.
    pub fn text(&self) -> String {
        let (start, end) = self.0.buffer.bounds();
        self.0.buffer.slice(&start, &end, true).into()
    }

    pub fn on_action(&self, f: impl Fn(Action) + 'static) {
        self.0.action.replace(Some(Rc::new(f)));
    }

    fn act(&self, action: Action) {
        let f = self.0.action.borrow().clone();
        if let Some(f) = f {
            f(action);
        }
    }

    /// Adds a room's message.
    pub fn push(&self, m: Message) {
        let max = self.0.ctx.chat.get().config.max_lines as usize;
        let reading = !self.0.at_end.get();
        let previous = self.0.messages.borrow().last().map(|m| m.peer_key.clone());
        let change = self.0.messages.borrow_mut().push(m, max, reading);
        // A redraw to come draws this one too.
        if self.0.redraw.get() {
            return;
        }
        match change {
            Change::ReplaceLast => {
                // What came before the message this one replaces.
                let messages = self.0.messages.borrow();
                let previous = messages.iter().rev().nth(1).map(|m| m.peer_key.clone());
                drop(messages);
                if let Some(mark) = self.0.marks.borrow_mut().pop_back() {
                    let mut start = self.0.buffer.iter_at_mark(&mark);
                    let mut end = self.0.buffer.end_iter();
                    self.0.buffer.delete(&mut start, &mut end);
                    self.0.buffer.delete_mark(&mark);
                }
                self.draw_last(previous.as_deref());
            }
            Change::Append => self.draw_last(previous.as_deref()),
            Change::Prune(_) | Change::Reset => self.queue_redraw(),
        }
    }

    /// Shows these messages in place of those before.
    pub fn reset(&self, messages: &[(&Message, MessageState)]) {
        self.0
            .messages
            .replace(messages.iter().map(|(m, _)| (*m).clone()).collect());
        self.0
            .states
            .replace(messages.iter().map(|(_, s)| *s).collect());
        self.queue_redraw();
    }

    fn draw_last(&self, previous: Option<&[u8]>) {
        let messages = self.0.messages.borrow();
        if let Some(m) = messages.last() {
            self.draw(m, messages.len() - 1, previous);
        }
    }

    /// Draws everything again, once for the changes until the next idle.
    fn queue_redraw(&self) {
        if self.0.redraw.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(inner) = weak.upgrade() {
                ChatView(inner).redraw();
            }
            glib::ControlFlow::Break
        });
    }

    fn redraw(&self) {
        let inner = &self.0;
        inner.redraw.set(false);
        inner.buffer.set_text("");
        for mark in inner.marks.take() {
            inner.buffer.delete_mark(&mark);
        }
        let table = inner.buffer.tag_table();
        for name in std::mem::take(&mut *inner.targets.borrow_mut()).keys() {
            if let Some(tag) = table.lookup(name) {
                table.remove(&tag);
            }
        }
        let messages = inner.messages.borrow();
        let mut previous: Option<&[u8]> = None;
        for (i, m) in messages.iter().enumerate() {
            self.draw(m, i, previous);
            previous = Some(&m.peer_key);
        }
    }

    fn make_tags(&self) {
        let b = &self.0.buffer;
        let tag = |name: &str, props: &[(&str, &dyn ToValue)]| {
            if let Some(tag) = b.create_tag(Some(name), &[]) {
                for (k, v) in props {
                    tag.set_property_from_value(k, &v.to_value());
                }
            }
        };
        tag("first", &[("pixels-above-lines", &5i32)]);
        tag("next", &[("pixels-above-lines", &2i32)]);
        tag("author", &[("weight", &700i32)]);
        tag("time", &[("scale", &0.8f64)]);
        tag("link", &[("underline", &gtk::pango::Underline::None)]);
        tag("nick", &[]);
        tag("green", &[]);
        tag("me", &[("style", &gtk::pango::Style::Italic)]);
        tag("tag", &[]);
        tag("code", &[("family", &"monospace")]);
        tag("combo", &[("weight", &800i32), ("scale", &1.25f64)]);
        for name in ["sent", "highlight", "failed", "faded"] {
            tag(name, &[]);
        }
        // Over every other color while the spoiler hides.
        tag("spoiler", &[]);
        self.color_tags();
    }

    /// Colors the tags for the light or the dark theme.
    fn color_tags(&self) {
        let dark = adw::StyleManager::default().is_dark();
        let table = self.0.buffer.tag_table();
        let set = |name: &str, property: &str, on_dark: &str, on_light: &str| {
            if let Some(tag) = table.lookup(name) {
                tag.set_property(property, if dark { on_dark } else { on_light });
            }
        };
        set("author", "foreground", "#ffffff", "#0e0e10");
        set("time", "foreground", "#a0a0a0", "#53535f");
        set("link", "foreground", "#00c2ff", "#005a77");
        set("green", "foreground", "#6ca528", "#3f6d0c");
        set("tag", "background", "#333c49", "#d3d3d9");
        set("code", "foreground", "#bbbbbb", "#53535f");
        set("combo", "foreground", "#f6854e", "#bd502d");
        set("sent", "paragraph-background", "#384250", "#e6e6ea");
        set("highlight", "paragraph-background", "#002547", "#cfe6fb");
        set("failed", "paragraph-background", "#730000", "#f3c4c4");
        set("faded", "foreground", "#6b7480", "#adadb8");
        set("spoiler", "foreground", "#000000", "#53535f");
        set("spoiler", "background", "#000000", "#53535f");
    }

    /// Appends to the text under the named tags.
    fn put(&self, text: &str, tags: &[&str]) {
        let mut end = self.0.buffer.end_iter();
        self.0.buffer.insert_with_tags_by_name(&mut end, text, tags);
    }

    /// A tag for a range that does `target` when clicked.
    fn target(&self, target: Target) -> String {
        let id = self.0.next.replace(self.0.next.get() + 1);
        let name = format!("target-{id}");
        self.0.buffer.create_tag(Some(&name), &[]);
        self.0.targets.borrow_mut().insert(name.clone(), target);
        name
    }

    fn draw(&self, m: &Message, index: usize, previous: Option<&[u8]>) {
        let inner = &self.0;
        let settings = inner.ctx.chat.get();
        let mark = inner
            .buffer
            .create_mark(None, &inner.buffer.end_iter(), true);
        inner.marks.borrow_mut().push_back(mark.clone());
        let assets = inner.assets.get();
        // Each hidden message keeps its place among the marks.
        if settings.ignores(m) || settings.config.hide_nsfw && assets.is_sensitive(m) {
            return;
        }
        let entities = m.entities.clone().unwrap_or_default();
        let me = entities.self_message.is_some();
        let hits = combo(m).filter(|_| settings.config.formatter_combo);
        let continued = previous == Some(m.peer_key.as_slice()) && !me && hits.is_none();

        if settings.config.show_time {
            self.put(&self.time(m.server_time, &settings), &["time"]);
        }
        if hits.is_none() && !continued {
            self.draw_author(m, me, &settings);
        }
        for span in format::spans(&m.body, &entities, &settings.config) {
            self.draw_span(&span, m, &assets, &settings);
        }
        if let Some(hits) = hits {
            let combo = self.target(Target::Combo(m.body.clone()));
            self.put(&format!(" {hits}× combo"), &["combo", &combo]);
        }
        self.put("\n", &[]);

        // Styles of the whole message.
        let start = inner.buffer.iter_at_mark(&mark);
        let end = inner.buffer.end_iter();
        let whole = |name: &str| inner.buffer.apply_tag_by_name(name, &start, &end);
        whole(if continued { "next" } else { "first" });
        let state = inner.states.borrow().get(index).copied();
        if state == Some(MessageState::Failed) {
            whole("failed");
        } else if settings.highlights(m, &inner.ctx.key) {
            whole("highlight");
        } else if m.peer_key == inner.ctx.key && hits.is_none() {
            whole("sent");
        }
        let selected = inner.selected.borrow();
        let stands_out = selected.is_empty()
            || selected.contains(&m.peer_key)
            || entities
                .nicks
                .iter()
                .any(|n| selected.contains(&n.peer_key));
        if !stands_out || state == Some(MessageState::Enqueued) {
            whole("faded");
        }
    }

    fn time(&self, ms: i64, settings: &Settings) -> String {
        let format = format::strftime(&settings.config.timestamp_format);
        glib::DateTime::from_unix_local(ms / 1000)
            .and_then(|t| t.format(&format))
            .map(|t| format!("{t} "))
            .unwrap_or_default()
    }

    fn draw_author(&self, m: &Message, me: bool, settings: &Settings) {
        // The color the user tagged the peer with, then the one of what
        // they watch.
        let watching = m
            .viewed_listing
            .as_ref()
            .filter(|_| {
                settings.config.user_presence_indicator() != UserPresenceIndicator::Disabled
            })
            .filter(|v| v.theme_color & 0xff_ffff != 0)
            .map(|v| format!("#{:06x}", v.theme_color & 0xff_ffff));
        let tagged = settings.tags.get(&m.peer_key).map(|t| t.color.clone());
        for color in [tagged, watching].into_iter().flatten() {
            if gdk::RGBA::parse(&color).is_ok() {
                let name = format!("bar-{color}");
                if self.0.buffer.tag_table().lookup(&name).is_none() {
                    self.0
                        .buffer
                        .create_tag(Some(&name), &[("foreground", &color)]);
                }
                self.put("▌", &[&name]);
            }
        }
        let peer = self.target(Target::Peer {
            who: Who {
                peer_key: m.peer_key.clone(),
                nick: m.nick.clone(),
            },
            viewed: m.viewed_listing.clone(),
        });
        if me {
            self.put(&m.nick, &[&peer, "me"]);
            self.put(" ", &[]);
        } else {
            self.put(&format!("{}:", m.nick), &["author", &peer]);
            self.put(" ", &[]);
        }
    }

    fn draw_span(&self, span: &Span, m: &Message, assets: &Assets, settings: &Settings) {
        let style = &span.style;
        let mut tags: Vec<String> = [
            (style.code, "code"),
            (style.green, "green"),
            (style.me, "me"),
            (style.tag, "tag"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_owned())
        .collect();
        let hidden = style.spoiler.is_some();
        let start = self.0.buffer.end_iter().offset();
        let mut sprite = None;
        let text = match &span.content {
            Content::Text(t) => t,
            Content::Link { text, url } => {
                tags.push("link".to_owned());
                tags.push(self.target(Target::Link(url.clone())));
                text
            }
            Content::Nick { text, peer_key } => {
                tags.push("nick".to_owned());
                tags.push(self.target(Target::Peer {
                    who: Who {
                        peer_key: peer_key.clone(),
                        nick: text.clone(),
                    },
                    viewed: None,
                }));
                text
            }
            Content::Emote { name, text, .. } => {
                if let Some(e) = assets.emote(name) {
                    sprite = self.0.emotes.get(e, settings.config.animate_forever);
                }
                tags.push(self.target(if can_combo(m) {
                    Target::Combo(m.body.clone())
                } else {
                    Target::Emote(text.clone())
                }));
                text
            }
        };
        match sprite.filter(|_| !hidden) {
            Some(sprite) => {
                let mut end = self.0.buffer.end_iter();
                self.0.buffer.insert_paintable(&mut end, &sprite);
                let from = self.0.buffer.iter_at_offset(start);
                let end = self.0.buffer.end_iter();
                for tag in &tags {
                    self.0.buffer.apply_tag_by_name(tag, &from, &end);
                }
                sprite.play();
            }
            None => {
                let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
                self.put(text, &tags);
            }
        }
        if hidden {
            let spoiler = self.target(Target::Spoiler);
            let from = self.0.buffer.iter_at_offset(start);
            let end = self.0.buffer.end_iter();
            self.0.buffer.apply_tag_by_name(&spoiler, &from, &end);
            self.0.buffer.apply_tag_by_name("spoiler", &from, &end);
        }
    }

    /// Keeps the newest message in view until the user scrolls back.
    fn follow_end(&self, scroll: &gtk::ScrolledWindow, resume: &gtk::Button) {
        let adjustment = scroll.vadjustment();
        let to_end = |a: &gtk::Adjustment| a.set_value(a.upper() - a.page_size());
        let height = Cell::new((0.0, 0.0));
        let pending = Rc::new(Cell::new(false));
        let grown = Rc::new(Cell::new(false));
        let weak = Rc::downgrade(&self.0);
        adjustment.connect_changed(move |a| {
            let now = (a.upper(), a.page_size());
            let grew = height.replace(now) != now;
            grown.set(grown.get() || grew);
            if pending.replace(true) {
                return;
            }
            // Not from here: the text view is in the middle of its layout,
            // and would draw at an offset the adjustment no longer has.
            let (a, weak) = (a.clone(), weak.clone());
            let (pending, grown) = (pending.clone(), grown.clone());
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                pending.set(false);
                let Some(inner) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if grown.replace(false) && inner.at_end.get() {
                    to_end(&a);
                }
                // As lines above are measured the text view moves its own
                // offset, and doesn't hear of it when the value is clamped.
                let drawn = f64::from(inner.text.visible_rect().y() + inner.text.top_margin());
                if (drawn - a.value()).abs() > 1.0 {
                    a.emit_by_name::<()>("value-changed", &[]);
                }
                glib::ControlFlow::Break
            });
        });
        let weak = Rc::downgrade(&self.0);
        let button = resume.clone();
        // The user's scrolling decides; the text growing doesn't.
        let user = move |a: &gtk::Adjustment| {
            let at_end = a.value() + a.page_size() >= a.upper() - END_SLACK;
            if let Some(inner) = weak.upgrade() {
                inner.at_end.set(at_end);
                button.set_visible(!at_end);
            }
        };
        let last = Cell::new((0.0, 0.0));
        adjustment.connect_value_changed(move |a| {
            let grew = last.replace((a.upper(), a.page_size())) != (a.upper(), a.page_size());
            if !grew {
                user(a);
            }
        });
        let weak = Rc::downgrade(&self.0);
        resume.connect_clicked(move |b| {
            if let Some(inner) = weak.upgrade() {
                inner.at_end.set(true);
            }
            b.set_visible(false);
            to_end(&adjustment);
        });
    }

    /// The clickable range at a point of the view, the innermost first.
    fn target_at(&self, x: f64, y: f64) -> Option<(gtk::TextTag, Target)> {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) =
            self.0
                .text
                .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let iter = self.0.text.iter_at_location(x, y)?;
        let targets = self.0.targets.borrow();
        iter.tags().into_iter().rev().find_map(|tag| {
            let target = targets.get(tag.name()?.as_str())?.clone();
            Some((tag, target))
        })
    }

    fn connect_input(&self) {
        let text = &self.0.text;
        let click = gtk::GestureClick::builder().button(0).build();
        let weak = Rc::downgrade(&self.0);
        click.connect_released(move |g, _, x, y| {
            let Some(view) = weak.upgrade().map(ChatView) else {
                return;
            };
            if view.0.buffer.has_selection() {
                return;
            }
            match g.current_button() {
                1 => view.click(x, y),
                3 => view.open_menu(x, y),
                _ => {}
            }
        });
        text.add_controller(click);
        // The view's own menu is for editing.
        let secondary = gtk::GestureClick::builder()
            .button(3)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(&self.0);
        secondary.connect_pressed(move |g, _, x, y| {
            if let Some(view) = weak.upgrade().map(ChatView)
                && matches!(view.target_at(x, y), Some((_, Target::Peer { .. })))
            {
                g.set_state(gtk::EventSequenceState::Claimed);
                view.open_menu(x, y);
            }
        });
        text.add_controller(secondary);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&self.0);
        motion.connect_motion(move |_, x, y| {
            if let Some(view) = weak.upgrade().map(ChatView) {
                let clickable = matches!(
                    view.target_at(x, y),
                    Some((_, t)) if !matches!(t, Target::Emote(_))
                );
                view.0
                    .text
                    .set_cursor_from_name(Some(if clickable { "pointer" } else { "text" }));
            }
        });
        text.add_controller(motion);

        let weak = Rc::downgrade(&self.0);
        text.connect_query_tooltip(move |_, x, y, keyboard, tooltip| {
            let Some(view) = weak.upgrade().map(ChatView).filter(|_| !keyboard) else {
                return false;
            };
            // A link says where it goes: its text is the sender's.
            let tip = match view.target_at(f64::from(x), f64::from(y)) {
                Some((_, Target::Link(url))) => url,
                Some((_, Target::Emote(name))) => name,
                Some((_, Target::Combo(_))) => "Click to keep the combo going".to_owned(),
                _ => return false,
            };
            tooltip.set_text(Some(&tip));
            true
        });

        let weak = Rc::downgrade(&self.0);
        text.connect_copy_clipboard(move |text| {
            if let Some(view) = weak.upgrade().map(ChatView)
                && let Some((start, end)) = view.0.buffer.selection_bounds()
            {
                text.stop_signal_emission_by_name("copy-clipboard");
                text.clipboard().set_text(&view.copied(start, &end));
            }
        });
    }

    /// The text between two places, each emote by its name.
    fn copied(&self, mut at: gtk::TextIter, end: &gtk::TextIter) -> String {
        let targets = self.0.targets.borrow();
        let mut out = String::new();
        while at < *end {
            if at.paintable().is_some() {
                let name =
                    at.tags()
                        .iter()
                        .find_map(|t| match targets.get(t.name()?.as_str())? {
                            Target::Emote(name) => Some(name.clone()),
                            Target::Combo(body) => Some(body.clone()),
                            _ => None,
                        });
                out.push_str(&name.unwrap_or_default());
            } else {
                out.push(at.char());
            }
            if !at.forward_char() {
                break;
            }
        }
        out
    }

    fn click(&self, x: f64, y: f64) {
        let Some((tag, target)) = self.target_at(x, y) else {
            if !self.0.selected.borrow().is_empty() {
                self.0.selected.borrow_mut().clear();
                self.queue_redraw();
            }
            return;
        };
        match target {
            Target::Peer { who, .. } => {
                let mut selected = self.0.selected.borrow_mut();
                if !selected.remove(&who.peer_key) {
                    selected.insert(who.peer_key);
                }
                drop(selected);
                self.queue_redraw();
            }
            Target::Link(url) => ui::open_uri(&self.0.root, &url),
            Target::Spoiler => {
                let table = self.0.buffer.tag_table();
                let (mut at, end) = self.0.buffer.bounds();
                // Reveals the range this spoiler's tag covers.
                while at < end && !at.has_tag(&tag) {
                    if !at.forward_to_tag_toggle(Some(&tag)) {
                        break;
                    }
                }
                let mut to = at;
                to.forward_to_tag_toggle(Some(&tag));
                if let Some(cover) = table.lookup("spoiler") {
                    if at.has_tag(&cover) {
                        self.0.buffer.remove_tag(&cover, &at, &to);
                    } else {
                        self.0.buffer.apply_tag(&cover, &at, &to);
                    }
                }
            }
            Target::Combo(body) => {
                // Only the newest message's combo goes on.
                let newest = self
                    .0
                    .messages
                    .borrow()
                    .last()
                    .is_some_and(|m| can_combo(m) && m.body == body);
                if newest {
                    self.act(Action::Send(body));
                }
            }
            Target::Emote(_) => {}
        }
    }

    fn open_menu(&self, x: f64, y: f64) {
        let Some((_, Target::Peer { who, viewed })) = self.target_at(x, y) else {
            return;
        };
        if who.peer_key == self.0.ctx.key {
            return;
        }
        let settings = self.0.ctx.chat.get();
        let highlighted = settings.highlights.contains_key(&who.peer_key);
        let ignored = settings.ignores.contains_key(&who.peer_key);
        drop(settings);

        let group = gio::SimpleActionGroup::new();
        let menu = gio::Menu::new();
        let add = |section: &gio::Menu, id: &str, label: &str, action: Action| {
            let entry = gio::SimpleAction::new(id, None);
            let weak = Rc::downgrade(&self.0);
            entry.connect_activate(move |_, _| {
                if let Some(inner) = weak.upgrade() {
                    ChatView(inner).act(action.clone());
                }
            });
            group.add_action(&entry);
            section.append(Some(label), Some(&format!("peer.{id}")));
        };
        let talk = gio::Menu::new();
        if let Some(viewed) = viewed.filter(|v| v.listing.is_some()) {
            add(
                &talk,
                "watch",
                "Watch What They're Watching",
                Action::Watch(viewed),
            );
        }
        add(&talk, "whisper", "Whisper", Action::Whisper(who.clone()));
        add(
            &talk,
            "mention",
            "Mention",
            Action::Mention(who.nick.clone()),
        );
        add(&talk, "copy", "Copy Name", Action::Copy(who.nick.clone()));
        menu.append_section(Some(&who.nick), &talk);
        let mark = gio::Menu::new();
        let label = if highlighted {
            "Unhighlight"
        } else {
            "Highlight"
        };
        add(
            &mark,
            "highlight",
            label,
            Action::Highlight(who.clone(), !highlighted),
        );
        let label = if ignored { "Unignore" } else { "Ignore" };
        add(
            &mark,
            "ignore",
            label,
            Action::Ignore(who.clone(), !ignored),
        );
        let colors = gio::Menu::new();
        for color in TAG_COLORS {
            let mut label = color.to_owned();
            if let Some(first) = label.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            let action = Action::Tag(who.clone(), Some(color.to_owned()));
            add(&colors, &format!("tag-{color}"), &label, action);
        }
        add(&colors, "untag", "No Color", Action::Tag(who.clone(), None));
        mark.append_submenu(Some("Tag"), &colors);
        menu.append_section(None, &mark);

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("peer", Some(&group));
        popover.set_parent(&self.0.text);
        popover.set_has_arrow(false);
        #[allow(clippy::cast_possible_truncation)]
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        // Its actions run after it closes.
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }
}
