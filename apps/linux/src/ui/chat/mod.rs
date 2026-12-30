// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat pane: the open threads' tabs, the menu they are opened from,
//! and the current thread.

mod composer;
mod menu;
mod prefs;
mod thread;
mod view;

pub use thread::{Thread, Topic};
pub use view::ChatView;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use strims_proto::chat::v1::WhisperThread;
use strims_proto::chat::v1::chat_frontend_methods::{WatchUiConfig, WatchWhispers};
use strims_proto::chat::v1::watch_whispers_response::Body;
use strims_proto::chat::v1::{WatchUiConfigRequest, WatchWhispersRequest, WatchWhispersResponse};

use crate::store::Store;
use crate::ui::{self, Ctx};

/// The profile's whisper threads by peer key.
pub type WhisperThreads = BTreeMap<Vec<u8>, WhisperThread>;

/// The chat pane. Clones share it.
#[derive(Clone)]
pub struct Panel(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    root: gtk::Box,
    mini_bar: gtk::Box,
    tabs: gtk::Box,
    stack: gtk::Stack,
    menu_button: gtk::ToggleButton,
    threads: RefCell<Vec<Thread>>,
    current: RefCell<Option<Topic>>,
    whispers: Store<WhisperThreads>,
}

impl Panel {
    pub fn new(ctx: &Ctx) -> Panel {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("chat");
        let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&tabs)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .build();
        let menu_button = gtk::ToggleButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Rooms, whispers and chat settings")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let header = gtk::Box::builder()
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .spacing(6)
            .build();
        header.append(&scroll);
        header.append(&menu_button);
        let stack = gtk::Stack::builder().vexpand(true).build();
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&stack);

        let panel = Panel(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            mini_bar: gtk::Box::new(gtk::Orientation::Horizontal, 0),
            tabs,
            stack,
            menu_button,
            threads: RefCell::default(),
            current: RefCell::default(),
            whispers: Store::default(),
        }));
        let menu = menu::build(ctx, &panel);
        let inner = &panel.0;
        inner.stack.add_named(&menu, Some("menu"));
        inner.menu_button.connect_toggled({
            let panel = panel.downgrade();
            move |_| {
                if let Some(p) = panel.upgrade() {
                    Panel(p).show_current();
                }
            }
        });
        panel.show_current();
        panel.watch();
        panel
    }

    fn downgrade(&self) -> std::rc::Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    /// The mini chats' bar, for the bottom of the window's content.
    pub fn mini_bar(&self) -> &gtk::Box {
        &self.0.mini_bar
    }

    fn whispers(&self) -> &Store<WhisperThreads> {
        &self.0.whispers
    }

    /// Follows the chat settings and the whispers.
    fn watch(&self) {
        let ctx = self.0.ctx.clone();
        ui::spawn_for(&self.0.root, async move {
            let mut events = ctx.api.stream::<WatchUiConfig>(WatchUiConfigRequest {});
            while let Some(Ok(event)) = events.next().await {
                if let Some(event) = event.config {
                    ctx.chat.update(|s| s.apply(event));
                }
            }
        });
        let panel = self.downgrade();
        let api = self.0.ctx.api.clone();
        ui::spawn_for(&self.0.root, async move {
            let mut events = api.stream::<WatchWhispers>(WatchWhispersRequest {});
            while let Some(Ok(event)) = events.next().await {
                let Some(panel) = panel.upgrade() else { return };
                Panel(panel).whisper_event(event);
            }
        });
    }

    fn whisper_event(&self, event: WatchWhispersResponse) {
        let topic = Topic::Whisper(event.peer_key.clone());
        let Some(body) = event.body else { return };
        match &body {
            Body::ThreadUpdate(t) => {
                let was = self
                    .0
                    .whispers
                    .get()
                    .get(&event.peer_key)
                    .map_or(0, |t| t.unread_count);
                let on_screen = self.thread(&topic).is_some_and(|t| t.on_screen());
                if t.unread_count > was
                    && !on_screen
                    && self.0.ctx.chat.get().config.notification_whisper
                {
                    self.notify(&topic, &format!("{} whispered to you", t.alias));
                }
                self.0
                    .whispers
                    .update(|w| w.insert(event.peer_key.clone(), t.clone()));
            }
            Body::ThreadDelete(_) => {
                self.0.whispers.update(|w| w.remove(&event.peer_key));
                self.close(&topic);
                return;
            }
            Body::WhisperUpdate(_) | Body::WhisperDelete(_) => {}
        }
        if let Some(thread) = self.thread(&topic) {
            thread.whisper_event(body);
        }
    }

    /// Shows a desktop notification, unless the window has the focus.
    fn notify(&self, topic: &Topic, body: &str) {
        let window = self.0.root.root().and_downcast::<gtk::Window>();
        let Some(window) = window.filter(|w| !w.is_active()) else {
            return;
        };
        if let Some(app) = window.application() {
            let notification = gtk::gio::Notification::new("Strims");
            notification.set_body(Some(body));
            app.send_notification(Some(&topic.id()), &notification);
        }
    }

    fn thread(&self, topic: &Topic) -> Option<Thread> {
        self.0
            .threads
            .borrow()
            .iter()
            .find(|t| t.topic() == topic)
            .cloned()
    }

    /// Opens a room, or shows it if it is open.
    pub fn open_room(&self, network_key: Vec<u8>, server_key: Vec<u8>, name: &str) {
        self.open(Topic::Room(server_key), network_key, name);
    }

    /// Opens the whispers with a peer.
    pub fn open_whispers(&self, peer_key: Vec<u8>, alias: &str) {
        let network_key = self.whisper_network();
        self.open(Topic::Whisper(peer_key), network_key, alias);
    }

    /// The network a new whisper goes over: the current room's, else the
    /// first.
    fn whisper_network(&self) -> Vec<u8> {
        let current = self.0.current.borrow().clone();
        current
            .and_then(|t| self.thread(&t))
            .map(|t| t.network_key().to_vec())
            .or_else(|| {
                let networks = self.0.ctx.networks.get();
                networks.ordered().first().map(|n| n.key.clone())
            })
            .unwrap_or_default()
    }

    fn open(&self, topic: Topic, network_key: Vec<u8>, name: &str) {
        if self.thread(&topic).is_none() {
            let thread = Thread::open(&self.0.ctx, topic.clone(), network_key, name);
            self.0.stack.add_named(thread.widget(), Some(&topic.id()));
            let panel = self.downgrade();
            thread.on_change({
                let topic = topic.clone();
                move |change| {
                    let Some(panel) = panel.upgrade().map(Panel) else {
                        return;
                    };
                    match change {
                        thread::Event::Label => panel.draw_tabs(),
                        thread::Event::Highlight(body) => panel.notify(&topic, &body),
                        thread::Event::Exit => panel.close(&topic),
                    }
                }
            });
            self.0.threads.borrow_mut().push(thread);
        }
        self.show(&topic);
    }

    /// Shows an open thread.
    pub fn show(&self, topic: &Topic) {
        self.0.current.replace(Some(topic.clone()));
        self.0.menu_button.set_active(false);
        self.show_current();
    }

    pub fn close(&self, topic: &Topic) {
        let at = self
            .0
            .threads
            .borrow()
            .iter()
            .position(|t| t.topic() == topic);
        let Some(at) = at else { return };
        let thread = self.0.threads.borrow_mut().remove(at);
        self.0.stack.remove(thread.widget());
        thread.close();
        if self.0.current.borrow().as_ref() == Some(topic) {
            let next = {
                let threads = self.0.threads.borrow();
                threads
                    .get(at)
                    .or_else(|| threads.last())
                    .map(|t| t.topic().clone())
            };
            self.0.current.replace(next);
        }
        self.show_current();
    }

    /// Leaves the rooms, as the session ends.
    pub fn close_all(&self) {
        for thread in self.0.threads.take() {
            thread.close();
        }
    }

    fn show_current(&self) {
        let current = self.0.current.borrow().clone();
        self.0.menu_button.set_sensitive(current.is_some());
        let menu = self.0.menu_button.is_active() || current.is_none();
        let name = match &current {
            Some(topic) if !menu => topic.id(),
            _ => "menu".to_owned(),
        };
        self.0.stack.set_visible_child_name(&name);
        for t in self.0.threads.borrow().iter() {
            t.set_shown(!menu && Some(t.topic()) == current.as_ref());
        }
        self.draw_tabs();
    }

    fn draw_tabs(&self) {
        ui::clear(&self.0.tabs);
        let current = self.0.current.borrow().clone();
        for t in self.0.threads.borrow().iter() {
            let label = t.label();
            let unread = t.unread();
            let face: gtk::Widget = match t.icon() {
                Some(icon) => gtk::Image::builder()
                    .paintable(&icon)
                    .pixel_size(32)
                    .overflow(gtk::Overflow::Hidden)
                    .css_classes(["logo"])
                    .build()
                    .upcast(),
                None => gtk::Label::builder()
                    .label(label.chars().take(2).collect::<String>())
                    .css_classes(["letter"])
                    .build()
                    .upcast(),
            };
            let overlay = gtk::Overlay::builder().child(&face).build();
            if unread > 0 {
                overlay.add_overlay(
                    &gtk::Label::builder()
                        .label(unread.to_string())
                        .css_classes(["badge"])
                        .halign(gtk::Align::End)
                        .valign(gtk::Align::End)
                        .build(),
                );
            }
            let tip = match unread {
                0 => label.clone(),
                n => format!("{label} ({n} unread)"),
            };
            let button = gtk::Button::builder()
                .child(&overlay)
                .tooltip_text(&tip)
                .css_classes(["flat", "tab"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&tip)]);
            if Some(t.topic()) == current.as_ref() {
                button.add_css_class("current");
            }
            button.connect_clicked({
                let panel = self.downgrade();
                let topic = t.topic().clone();
                move |_| {
                    if let Some(p) = panel.upgrade() {
                        Panel(p).show(&topic);
                    }
                }
            });
            // A middle click closes a tab, as in a browser.
            let click = gtk::GestureClick::builder().button(0).build();
            click.connect_released({
                let panel = self.downgrade();
                let topic = t.topic().clone();
                move |g, _, _, _| {
                    if matches!(g.current_button(), 2 | 3)
                        && let Some(p) = panel.upgrade()
                    {
                        // Out of the tab's own handler: closing drops it.
                        let topic = topic.clone();
                        glib::idle_add_local_once(move || Panel(p).close(&topic));
                    }
                }
            });
            button.add_controller(click);
            self.0.tabs.append(&button);
        }
    }
}
