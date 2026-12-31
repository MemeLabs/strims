// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat pane: the open threads' tabs, the menu they are opened from,
//! and the current thread.

mod cast;
mod composer;
mod emoji;
mod emote_menu;
mod menu;
mod mini;
mod prefs;
mod thread;
mod topics;
mod user_menu;
pub mod view;

pub use thread::{Thread, Topic};
pub use view::ChatView;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::chat::v1::WhisperThread;
use strims_proto::chat::v1::chat_frontend_methods::{WatchUiConfig, WatchWhispers};
use strims_proto::chat::v1::watch_whispers_response::Body;
use strims_proto::chat::v1::{WatchUiConfigRequest, WatchWhispersRequest, WatchWhispersResponse};

use self::mini::{Ask, Bar, MiniChat};
use self::topics::Topics;
use crate::store::Store;
use crate::ui::{self, Ctx, Go};

/// The widest the menu is beside a chat.
const MENU_WIDTH: f64 = 420.0;
/// The most a badge counts to.
const MAX_BADGE: u32 = 100;

/// The profile's whisper threads by peer key.
pub type WhisperThreads = BTreeMap<Vec<u8>, WhisperThread>;

/// The chat pane. Clones share it.
#[derive(Clone)]
pub struct Panel(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    root: gtk::Box,
    header: gtk::Box,
    /// The menu, over the current thread.
    split: adw::OverlaySplitView,
    /// Holds the gems.
    row: gtk::Box,
    gems: RefCell<Vec<Gem>>,
    stack: gtk::Stack,
    bar: Bar,
    minis: RefCell<Vec<MiniChat>>,
    threads: RefCell<Vec<Thread>>,
    topics: RefCell<Topics<Topic>>,
    whispers: Store<WhisperThreads>,
}

impl Panel {
    pub fn new(ctx: &Ctx) -> Panel {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("chat");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&row)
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
        stack.add_named(
            &gtk::Box::new(gtk::Orientation::Vertical, 0),
            Some("nothing"),
        );
        let split = adw::OverlaySplitView::builder()
            .content(&stack)
            .collapsed(true)
            .show_sidebar(false)
            .enable_show_gesture(false)
            .enable_hide_gesture(false)
            .min_sidebar_width(300.0)
            .sidebar_width_fraction(1.0)
            .vexpand(true)
            .build();
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&split);
        split
            .bind_property("show-sidebar", &menu_button, "active")
            .bidirectional()
            .sync_create()
            .build();

        let panel = Panel(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            header,
            split,
            row,
            gems: RefCell::default(),
            stack,
            bar: Bar::new(),
            minis: RefCell::default(),
            threads: RefCell::default(),
            topics: RefCell::default(),
            whispers: Store::default(),
        }));
        let inner = &panel.0;
        inner.split.set_sidebar(Some(&menu::build(ctx, &panel)));
        inner.split.connect_show_sidebar_notify({
            let panel = panel.downgrade();
            move |_| {
                if let Some(p) = panel.upgrade() {
                    Panel(p).sync();
                }
            }
        });
        inner.bar.on_capacity({
            let panel = panel.downgrade();
            move |capacity| {
                if let Some(p) = panel.upgrade().map(Panel) {
                    p.0.topics.borrow_mut().set_capacity(capacity);
                    p.sync();
                }
            }
        });
        ctx.prefs.watch(&inner.root, {
            let panel = panel.downgrade();
            move |prefs| {
                if let Some(p) = panel.upgrade() {
                    p.bar.set_chat_left(prefs.chat_left);
                    p.split.set_sidebar_position(if prefs.chat_left {
                        gtk::PackType::Start
                    } else {
                        gtk::PackType::End
                    });
                }
            }
        });
        panel.close_menu_from_outside();
        panel.sync();
        panel.watch();
        panel
    }

    fn downgrade(&self) -> std::rc::Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    /// The row of the gems and the menu's button, for the window's own buttons.
    pub fn header(&self) -> &gtk::Box {
        &self.0.header
    }

    /// The mini chats' bar, for the bottom of the window's content.
    pub fn mini_bar(&self) -> &gtk::Box {
        self.0.bar.widget()
    }

    /// Whether the mini chats stay while their bar is hidden, as under a full
    /// screen picture; else they go back to the pane.
    pub fn set_mini_kept(&self, kept: bool) {
        self.0.bar.set_kept(kept);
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
        self.open(Topic::Room(server_key), Some(network_key), name);
    }

    /// Opens the whispers with a peer, over a network they are on.
    pub fn open_whispers(&self, peer_key: Vec<u8>, alias: &str) {
        self.open(Topic::Whisper(peer_key), None, alias);
    }

    fn open(&self, topic: Topic, network: Option<Vec<u8>>, name: &str) {
        if self.thread(&topic).is_none() {
            let thread = Thread::open(&self.0.ctx, topic.clone(), network, name);
            self.0.stack.add_named(thread.widget(), Some(&topic.id()));
            let panel = self.downgrade();
            thread.on_change({
                let topic = topic.clone();
                move |change| {
                    if let Some(panel) = panel.upgrade().map(Panel) {
                        panel.thread_event(&topic, change);
                    }
                }
            });
            self.0.threads.borrow_mut().push(thread);
        }
        self.show(&topic);
    }

    fn thread_event(&self, topic: &Topic, event: thread::Event) {
        match event {
            thread::Event::Label => self.draw_labels(),
            thread::Event::Highlight(body) => self.notify(topic, &body),
            thread::Event::Whisper(who) => {
                let network = self.thread(topic).map(|t| t.network_key());
                self.open(Topic::Whisper(who.peer_key.clone()), network, &who.nick);
                // A mini chat's: the pane may be hidden.
                self.0.ctx.go(Go::Whisper {
                    peer_key: who.peer_key,
                    alias: who.nick,
                });
            }
            thread::Event::Exit => self.close(topic),
        }
    }

    /// Shows an open thread, where it is.
    pub fn show(&self, topic: &Topic) {
        self.0.topics.borrow_mut().open(topic.clone());
        if let Some(chat) = self.mini(topic) {
            chat.set_minimized(false);
            chat.thread().focus();
        }
        self.0.split.set_show_sidebar(false);
        self.sync();
    }

    /// Makes a gem a mini chat.
    pub fn pop_out(&self, topic: &Topic) {
        self.0.topics.borrow_mut().pop_out(topic);
        self.sync();
        if let Some(chat) = self.mini(topic) {
            chat.thread().focus();
        }
    }

    fn put_back(&self, topic: &Topic) {
        self.0.topics.borrow_mut().put_back(topic);
        self.0.split.set_show_sidebar(false);
        self.sync();
        if !self.0.root.is_mapped() {
            self.toggle_pane();
        }
    }

    pub fn close(&self, topic: &Topic) {
        let thread = {
            let mut threads = self.0.threads.borrow_mut();
            let at = threads.iter().position(|t| t.topic() == topic);
            at.map(|at| threads.remove(at))
        };
        let Some(thread) = thread else { return };
        self.0.topics.borrow_mut().close(topic);
        self.sync();
        self.0.stack.remove(thread.widget());
        thread.close();
    }

    /// Leaves the rooms, as the session ends.
    pub fn close_all(&self) {
        for thread in self.0.threads.take() {
            thread.close();
        }
    }

    fn mini(&self, topic: &Topic) -> Option<MiniChat> {
        let minis = self.0.minis.borrow();
        minis.iter().find(|c| c.thread().topic() == topic).cloned()
    }

    /// Shows or hides the pane, which its window does.
    fn toggle_pane(&self) {
        let _ = self.0.root.activate_action("win.toggle-chat", None);
    }

    /// Closes the menu, and with no thread under it the pane.
    fn close_menu(&self) {
        if self.0.topics.borrow().active().is_some() {
            self.0.split.set_show_sidebar(false);
        } else {
            self.toggle_pane();
        }
    }

    /// Puts each thread where its topic is.
    fn sync(&self) {
        let inner = &self.0;
        let topics = inner.topics.borrow().clone();
        let gone: Vec<MiniChat> = inner
            .minis
            .borrow_mut()
            .extract_if(.., |c| !topics.mini().contains(c.thread().topic()))
            .collect();
        for chat in gone {
            inner.bar.remove(&chat);
            chat.release();
            let thread = chat.thread();
            inner
                .stack
                .add_named(thread.widget(), Some(&thread.topic().id()));
        }
        for topic in topics.mini().iter().rev() {
            let Some(thread) = self.thread(topic).filter(|_| self.mini(topic).is_none()) else {
                continue;
            };
            inner.stack.remove(thread.widget());
            let panel = self.downgrade();
            let chat = MiniChat::new(&thread, {
                let topic = topic.clone();
                move |ask| {
                    if let Some(panel) = panel.upgrade().map(Panel) {
                        match ask {
                            Ask::Return => panel.put_back(&topic),
                            Ask::Close => panel.close(&topic),
                        }
                    }
                }
            });
            inner.bar.add(&chat);
            inner.minis.borrow_mut().push(chat);
        }

        // With no thread the menu is all there is.
        let active = topics.active();
        inner.split.set_max_sidebar_width(if active.is_some() {
            MENU_WIDTH
        } else {
            f64::from(i32::MAX)
        });
        let menu = inner.split.shows_sidebar();
        if active.is_none() && !menu {
            // Which syncs again.
            inner.split.set_show_sidebar(true);
            return;
        }
        let name = active.map_or_else(|| "nothing".to_owned(), Topic::id);
        inner.stack.set_visible_child_name(&name);
        for topic in topics.main() {
            if let Some(thread) = self.thread(topic) {
                thread.set_shown(!menu && Some(topic) == active);
            }
        }
        self.draw_labels();
    }

    /// A press beside the pane closes its menu.
    fn close_menu_from_outside(&self) {
        let press = Rc::new(RefCell::new(None::<(gtk::Window, gtk::GestureClick)>));
        self.0.root.connect_map({
            let (panel, press) = (self.downgrade(), press.clone());
            move |root| {
                let Some(window) = root.root().and_downcast::<gtk::Window>() else {
                    return;
                };
                let click = gtk::GestureClick::builder()
                    .button(0)
                    .propagation_phase(gtk::PropagationPhase::Capture)
                    .build();
                let panel = panel.clone();
                click.connect_pressed(move |g, _, x, y| {
                    let (Some(panel), Some(window)) = (panel.upgrade().map(Panel), g.widget())
                    else {
                        return;
                    };
                    // A popover's presses come here too, but aren't at a
                    // place in the window.
                    let surface = window.native().and_then(|n| n.surface());
                    if g.current_event().is_some_and(|e| e.surface() != surface) {
                        return;
                    }
                    let inside = window.pick(x, y, gtk::PickFlags::DEFAULT).is_none_or(|at| {
                        at.is_ancestor(&panel.0.root)
                            || at == *panel.0.root.upcast_ref::<gtk::Widget>()
                            || at.ancestor(adw::Dialog::static_type()).is_some()
                    });
                    if !inside && panel.0.topics.borrow().active().is_some() {
                        panel.0.split.set_show_sidebar(false);
                    }
                });
                window.add_controller(click.clone());
                press.replace(Some((window, click)));
            }
        });
        self.0.root.connect_unmap(move |_| {
            if let Some((window, click)) = press.take() {
                window.remove_controller(&click);
            }
        });
    }

    /// Draws the gems, and the mini chats' titles.
    fn draw_labels(&self) {
        for chat in self.0.minis.borrow().iter() {
            chat.draw_title();
        }
        let topics = self.0.topics.borrow().clone();
        let open = topics.main().iter().filter_map(|t| self.thread(t));
        let open: Vec<Thread> = open.collect();
        // They stay as they are redrawn: one may be pressed, or have the focus.
        let mut gems = self.0.gems.take();
        let goes = |gem: &Gem| !open.iter().any(|t| *t.topic() == gem.topic);
        let gone = gems.iter().position(|g| g.button.has_focus() && goes(g));
        gems.retain(|gem| {
            let goes = goes(gem);
            if goes {
                self.0.row.remove(&gem.button);
            }
            !goes
        });
        for (at, thread) in open.iter().enumerate() {
            let old = gems.iter().position(|g| g.topic == *thread.topic());
            let mut gem = old.map_or_else(|| self.gem(thread.topic()), |at| gems.remove(at));
            gem.draw(thread, Some(thread.topic()) == topics.active());
            let before = at.checked_sub(1).and_then(|at| gems.get(at));
            let before = before.map(|g: &Gem| &g.button);
            self.0.row.reorder_child_after(&gem.button, before);
            gems.insert(at.min(gems.len()), gem);
        }
        // The focus of a gem that went is the next's.
        let next = gone.and_then(|at| gems.get(at).or(gems.last()));
        let next = next.map(|g| g.button.clone());
        self.0.gems.replace(gems);
        if let Some(next) = next {
            next.grab_focus();
        }
    }

    fn gem(&self, topic: &Topic) -> Gem {
        let button = gtk::Button::builder().css_classes(["flat", "tab"]).build();
        button.connect_clicked({
            let (panel, topic) = (self.downgrade(), topic.clone());
            move |_| {
                if let Some(p) = panel.upgrade() {
                    Panel(p).show(&topic);
                }
            }
        });
        on_context_menu(&button, {
            let (panel, topic) = (self.downgrade(), topic.clone());
            move |gem, at| {
                if let Some(p) = panel.upgrade() {
                    Panel(p).open_gem_menu(&topic, gem, at);
                }
            }
        });
        self.0.row.append(&button);
        Gem {
            topic: topic.clone(),
            button,
            drawn: None,
        }
    }

    fn open_gem_menu(&self, topic: &Topic, gem: &gtk::Widget, at: Option<(f64, f64)>) {
        let unread = self.thread(topic).is_some_and(|t| t.unread() > 0);
        let room = self.0.topics.borrow().capacity() > 0;
        let item = |label, enabled, f: fn(&Panel, &Topic)| {
            let (panel, topic) = (self.downgrade(), topic.clone());
            let act: Box<dyn Fn()> = Box::new(move || {
                if let Some(p) = panel.upgrade() {
                    f(&Panel(p), &topic);
                }
            });
            (label, enabled, act)
        };
        // The gem may go under it: the pane holds the menu.
        popup_menu(
            &self.0.root,
            gem,
            at,
            vec![
                item("Mark as Read", unread, |p, t| {
                    if let Some(t) = p.thread(t) {
                        t.mark_read();
                    }
                }),
                item("Open Mini Chat", room, Panel::pop_out),
                item("Close", true, Panel::close),
            ],
        );
    }
}

/// An open thread's button in the pane's header.
struct Gem {
    topic: Topic,
    button: gtk::Button,
    /// The label, icon and unread count it shows.
    drawn: Option<(String, Option<gdk::Texture>, u32)>,
}

impl Gem {
    fn draw(&mut self, thread: &Thread, current: bool) {
        if current {
            self.button.add_css_class("current");
        } else {
            self.button.remove_css_class("current");
        }
        self.button
            .update_state(&[gtk::accessible::State::Selected(Some(current))]);
        let now = (thread.label(), thread.icon(), thread.unread());
        if self.drawn.as_ref() == Some(&now) {
            return;
        }
        let (label, icon, unread) = &now;
        let face: gtk::Widget = match icon {
            Some(icon) => gtk::Image::builder()
                .paintable(icon)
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
        // A press is the button's, whose face may change under it.
        let overlay = gtk::Overlay::builder()
            .child(&face)
            .can_target(false)
            .build();
        if let Some(badge) = badge(*unread) {
            badge.set_halign(gtk::Align::End);
            badge.set_valign(gtk::Align::End);
            overlay.add_overlay(&badge);
        }
        self.button.set_child(Some(&overlay));
        let tip = match unread {
            0 => label.clone(),
            n => format!("{label} ({n} unread)"),
        };
        self.button.set_tooltip_text(Some(&tip));
        self.button
            .update_property(&[gtk::accessible::Property::Label(&tip)]);
        self.drawn = Some(now);
    }
}

/// How many are unread, if any are.
fn badge(unread: u32) -> Option<gtk::Label> {
    (unread > 0).then(|| {
        gtk::Label::builder()
            .label(match unread {
                0..=MAX_BADGE => unread.to_string(),
                _ => format!("{MAX_BADGE}+"),
            })
            .css_classes(["badge"])
            .build()
    })
}

/// Calls `f` for a right click on the widget, with its place, or for the
/// keys that open a menu.
fn on_context_menu(
    widget: &impl IsA<gtk::Widget>,
    f: impl Fn(&gtk::Widget, Option<(f64, f64)>) + 'static,
) {
    let f = Rc::new(f);
    let click = gtk::GestureClick::builder().button(3).build();
    click.connect_pressed({
        let f = f.clone();
        move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(widget) = g.widget() {
                f(&widget, Some((x, y)));
            }
        }
    });
    widget.add_controller(click);
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10"),
        Some(gtk::CallbackAction::new(move |widget, _| {
            f(widget, None);
            glib::Propagation::Stop
        })),
    ));
    widget.add_controller(keys);
}

/// A menu's item: its label, whether it is enabled, and what it does.
type MenuItem = (&'static str, bool, Box<dyn Fn()>);

/// Opens a menu of these items as [`popup`] does.
fn popup_menu(
    parent: &gtk::Box,
    at: &gtk::Widget,
    point: Option<(f64, f64)>,
    items: Vec<MenuItem>,
) {
    let menu = gio::Menu::new();
    let group = gio::SimpleActionGroup::new();
    for (i, (label, enabled, act)) in items.into_iter().enumerate() {
        let action = gio::SimpleAction::new(&format!("item-{i}"), None);
        action.set_enabled(enabled);
        action.connect_activate(move |_, _| act());
        group.add_action(&action);
        menu.append(Some(label), Some(&format!("menu.item-{i}")));
    }
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("menu", Some(&group));
    popup(&popover, parent, at, point);
}

/// Opens a menu at a point of `at`, or under it. `parent` holds it, as a box
/// can: one a text view holds as it is destroyed never lets go of it.
fn popup(
    popover: &gtk::PopoverMenu,
    parent: &gtk::Box,
    at: &impl IsA<gtk::Widget>,
    point: Option<(f64, f64)>,
) {
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_parent(parent);
    let (x, y) = point.unwrap_or((0.0, f64::from(at.height())));
    #[allow(clippy::cast_possible_truncation)]
    let place = at
        .compute_point(parent, &gtk::graphene::Point::new(x as f32, y as f32))
        .map(|p| gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1));
    popover.set_pointing_to(place.as_ref());
    // Its actions run after it closes.
    popover.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}
