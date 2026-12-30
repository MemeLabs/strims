// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A signed-in session: the header, the networks, the directory or the
//! player, and chat.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use strims_proto::network::v1::WatchNetworksRequest;
use strims_proto::network::v1::directory::FrontendWatchAssetBundlesRequest;
use strims_proto::network::v1::directory::directory_frontend_methods::WatchAssetBundles;
use strims_proto::network::v1::network_frontend_methods::Watch as WatchNetworks;
use strims_proto::notification::v1::notification::Status;
use strims_proto::notification::v1::notification_frontend_methods::{
    Dismiss, Watch as WatchNotifications,
};
use strims_proto::notification::v1::{DismissRequest, Notification, WatchRequest, event};

use super::chat::Panel;
use super::directory::{self, Filter};
use super::player::PlayerView;
use super::{Ctx, Go, logo, nav, settings, spawn_for};
use crate::store::Store;

/// The chat's width beside the content.
const CHAT_WIDTH: f64 = 420.0;
/// Below this the chat covers the content.
const NARROW: f64 = 900.0;

/// The session's views. Clones share them.
#[derive(Clone)]
pub struct Shell(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    root: adw::BreakpointBin,
    toolbar: adw::ToolbarView,
    nav: gtk::Widget,
    split: adw::OverlaySplitView,
    pages: gtk::Stack,
    mini: gtk::Overlay,
    player: PlayerView,
    chat: Panel,
    filter: Store<Filter>,
    /// The directory's network; it stays the one while a stream plays.
    current: Store<Option<Vec<u8>>>,
    search: gtk::SearchEntry,
    settings: RefCell<Option<adw::Dialog>>,
}

impl Shell {
    pub fn new(ctx: &Ctx) -> Shell {
        let home = gtk::Button::builder()
            .child(
                &gtk::Image::builder()
                    .paintable(&logo().unwrap_or_else(empty))
                    .pixel_size(28)
                    .build(),
            )
            .tooltip_text("Directory")
            .css_classes(["flat"])
            .build();
        home.update_property(&[gtk::accessible::Property::Label("Directory")]);
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search…")
            .width_request(200)
            .hexpand(true)
            .build();
        let chat_button = gtk::ToggleButton::builder()
            .icon_name("user-available-symbolic")
            .tooltip_text("Chat (Alt+R)")
            .build();
        chat_button.update_property(&[gtk::accessible::Property::Label("Chat")]);
        let menu = gio::Menu::new();
        let main = gio::Menu::new();
        main.append(Some("Settings"), Some("win.settings::profile"));
        main.append(Some("Swap Chat Side"), Some("win.swap-chat"));
        main.append(Some("Fill Window with Chat"), Some("win.full-chat"));
        let session = gio::Menu::new();
        session.append(Some("Log Out"), Some("win.log-out"));
        menu.append_section(Some(&ctx.name), &main);
        menu.append_section(None, &session);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Menu")
            .menu_model(&menu)
            .primary(true)
            .build();
        let header = adw::HeaderBar::new();
        header.pack_start(&home);
        header.set_title_widget(Some(
            &adw::Clamp::builder()
                .maximum_size(300)
                .child(&search)
                .build(),
        ));
        header.pack_end(&menu_button);
        header.pack_end(&chat_button);

        let filter = Store::<Filter>::default();
        let current = Store::default();
        let nav = nav::build(ctx, &current);
        let player = PlayerView::new(ctx);
        let pages = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        pages.add_named(&directory::build(ctx, &filter), Some("directory"));
        pages.add_named(player.page(), Some("player"));
        let mini = gtk::Overlay::builder().child(&pages).build();
        let chat = Panel::new(ctx);
        let split = adw::OverlaySplitView::builder()
            .content(&mini)
            .sidebar(chat.widget())
            .sidebar_position(gtk::PackType::End)
            .max_sidebar_width(CHAT_WIDTH)
            .min_sidebar_width(CHAT_WIDTH.min(320.0))
            .sidebar_width_fraction(0.4)
            .hexpand(true)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&nav);
        body.append(&split);
        let toolbar = adw::ToolbarView::builder()
            .content(&body)
            .top_bar_style(adw::ToolbarStyle::Raised)
            .build();
        toolbar.add_top_bar(&header);
        let root = adw::BreakpointBin::builder()
            .child(&toolbar)
            .width_request(360)
            .height_request(300)
            .build();
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        root.add_breakpoint(narrow);

        split
            .bind_property("show-sidebar", &chat_button, "active")
            .bidirectional()
            .sync_create()
            .build();
        let shell = Shell(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            toolbar,
            nav,
            split,
            pages,
            mini,
            player,
            chat,
            filter,
            current,
            search,
            settings: RefCell::default(),
        }));
        shell.connect(&home);
        shell.watch();
        shell
    }

    pub fn widget(&self) -> &adw::BreakpointBin {
        &self.0.root
    }

    pub fn chat(&self) -> &Panel {
        &self.0.chat
    }

    pub fn player(&self) -> &PlayerView {
        &self.0.player
    }

    fn with(&self) -> impl Fn(&dyn Fn(&Shell)) + Clone + 'static {
        let weak = Rc::downgrade(&self.0);
        move |f| {
            if let Some(inner) = weak.upgrade() {
                f(&Shell(inner));
            }
        }
    }

    fn connect(&self, home: &gtk::Button) {
        let inner = &self.0;
        let with = self.with();
        home.connect_clicked({
            let ctx = inner.ctx.clone();
            move |_| ctx.go(Go::Directory(None))
        });
        inner.search.connect_search_changed({
            let with = with.clone();
            move |entry| {
                let query = entry.text().to_string();
                with(&|s| {
                    if !query.is_empty() {
                        s.show_directory();
                    }
                    s.0.filter.update(|f| f.query.clone_from(&query));
                });
            }
        });
        inner.ctx.on_go({
            let with = with.clone();
            move |to| with(&|s| s.go(to.clone()))
        });
        inner.player.on_closed({
            let with = with.clone();
            move || with(&|s| s.show_directory())
        });
        inner.ctx.prefs.watch(&inner.root, {
            let split = inner.split.clone();
            move |p| {
                split.set_sidebar_position(if p.chat_left {
                    gtk::PackType::Start
                } else {
                    gtk::PackType::End
                });
                if !split.is_collapsed() {
                    split.set_show_sidebar(p.show_chat);
                }
            }
        });
        inner.split.connect_show_sidebar_notify({
            let ctx = inner.ctx.clone();
            move |split| {
                let show = split.shows_sidebar();
                if !split.is_collapsed() && ctx.prefs.get().show_chat != show {
                    let ctx = ctx.clone();
                    gtk::glib::idle_add_local_once(move || ctx.set_prefs(|p| p.show_chat = show));
                }
            }
        });
    }

    /// Follows the networks, their icons and the notifications.
    fn watch(&self) {
        let ctx = self.0.ctx.clone();
        spawn_for(&self.0.root, async move {
            let mut events = ctx.api.stream::<WatchNetworks>(WatchNetworksRequest {});
            loop {
                match events.next().await {
                    Some(Ok(e)) => {
                        if let Some(body) = e.event.and_then(|e| e.body) {
                            ctx.networks.update(|n| n.apply(body));
                        }
                    }
                    Some(Err(e)) => {
                        ctx.toast(&format!("Disconnected: {e}"));
                        return;
                    }
                    None => return,
                }
            }
        });
        let ctx = self.0.ctx.clone();
        spawn_for(&self.0.root, async move {
            let mut events = ctx
                .api
                .stream::<WatchAssetBundles>(FrontendWatchAssetBundlesRequest {});
            while let Some(Ok(e)) = events.next().await {
                if let Some(icon) = e.asset_bundle.and_then(|b| b.icon) {
                    ctx.networks.update(|n| n.icons.insert(e.network_id, icon));
                }
            }
        });
        let ctx = self.0.ctx.clone();
        let root = self.0.root.downgrade();
        spawn_for(&self.0.root, async move {
            let mut events = ctx.api.stream::<WatchNotifications>(WatchRequest {});
            while let Some(Ok(e)) = events.next().await {
                if let (Some(event::Body::Notification(n)), Some(root)) =
                    (e.event.and_then(|e| e.body), root.upgrade())
                {
                    notify(&ctx, &root, n);
                }
            }
        });
    }

    fn show_directory(&self) {
        let inner = &self.0;
        if inner.pages.visible_child_name().as_deref() == Some("directory")
            && !inner.player.is_open()
        {
            self.set_mini(false);
            return;
        }
        inner.pages.set_visible_child_name("directory");
        self.set_mini(inner.player.is_open());
    }

    /// Puts the picture in the corner of the directory, or back on its page.
    fn set_mini(&self, mini: bool) {
        let inner = &self.0;
        let stage = inner.player.take_stage();
        let held = stage.parent().and_downcast::<gtk::Frame>();
        if let Some(frame) = held {
            if mini {
                return;
            }
            frame.set_child(gtk::Widget::NONE);
            inner.mini.remove_overlay(&frame);
        }
        if !mini {
            inner.player.return_stage();
            return;
        }
        let frame = gtk::Frame::builder()
            .child(&stage)
            .width_request(320)
            .height_request(180)
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(16)
            .margin_bottom(16)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["mini-player"])
            .build();
        let click = gtk::GestureClick::new();
        let with = self.with();
        click.connect_released(move |_, _, _, _| {
            let with = with.clone();
            // It takes the frame this click is on apart.
            gtk::glib::idle_add_local_once(move || with(&|s| s.show_player()));
        });
        frame.add_controller(click);
        inner.mini.add_overlay(&frame);
    }

    fn show_player(&self) {
        if self.0.player.is_open() {
            self.set_mini(false);
            self.0.pages.set_visible_child_name("player");
        }
    }

    pub fn go(&self, to: Go) {
        let inner = &self.0;
        match to {
            Go::Directory(network) => {
                inner.current.update(|c| c.clone_from(&network));
                inner.filter.update(|f| f.network = network);
                self.show_directory();
            }
            Go::Watch {
                network_key,
                listing,
            } => {
                inner.player.open(&network_key, &listing);
                self.show_player();
            }
            Go::Whisper { peer_key, alias } => {
                inner.split.set_show_sidebar(true);
                inner.chat.open_whispers(peer_key, &alias);
            }
            Go::Settings(page) => self.open_settings(page),
        }
    }

    pub fn open_settings(&self, page: &str) {
        let old = self.0.settings.take();
        if let Some(old) = old {
            old.force_close();
        }
        let dialog = settings::build(&self.0.ctx, page);
        dialog.present(Some(&self.0.root));
        self.0.settings.replace(Some(dialog));
    }

    /// Covers the window with the picture alone.
    pub fn set_fullscreen(&self, on: bool) {
        let inner = &self.0;
        if on {
            self.show_player();
        }
        inner.toolbar.set_reveal_top_bars(!on);
        inner.nav.set_visible(!on);
        if let Some(meta) = inner.player.page().last_child() {
            meta.set_visible(!on);
        }
        inner
            .split
            .set_show_sidebar(!on && inner.ctx.prefs.get().show_chat);
    }

    pub fn toggle_chat(&self) {
        let split = &self.0.split;
        split.set_show_sidebar(!split.shows_sidebar());
    }

    pub fn swap_chat(&self) {
        self.0.ctx.set_prefs(|p| p.chat_left = !p.chat_left);
    }

    /// Gives the chat the whole window, or its side again.
    pub fn toggle_full_chat(&self) {
        let split = &self.0.split;
        let full = split.max_sidebar_width() <= CHAT_WIDTH;
        split.set_max_sidebar_width(if full { 10_000.0 } else { CHAT_WIDTH });
        split.set_sidebar_width_fraction(if full { 1.0 } else { 0.4 });
        self.0.mini.set_visible(!full);
        self.0.nav.set_visible(!full);
        split.set_show_sidebar(true);
    }

    pub fn focus_search(&self) {
        self.0.search.grab_focus();
    }

    /// Leaves the rooms and what plays, as the session ends.
    pub fn close(&self) {
        self.0.chat.close_all();
        self.0.player.close();
        if let Some(dialog) = self.0.settings.take() {
            dialog.force_close();
        }
    }
}

fn empty() -> gtk::gdk::Texture {
    gtk::gdk::MemoryTexture::new(
        1,
        1,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &gtk::glib::Bytes::from_static(&[0; 4]),
        4,
    )
    .upcast()
}

/// Shows a notification in the window, or on the desktop when the window
/// isn't the one in use.
fn notify(ctx: &Ctx, root: &adw::BreakpointBin, n: Notification) {
    let text = match (n.title.as_str(), n.message.as_str()) {
        (title, "") => title.to_owned(),
        ("", message) => message.to_owned(),
        (title, message) => format!("{title}: {message}"),
    };
    let toast = adw::Toast::builder()
        .title(&text)
        .use_markup(false)
        .timeout(if n.status() == Status::Error { 0 } else { 6 })
        .build();
    toast.connect_dismissed({
        let (ctx, id) = (ctx.clone(), n.id);
        move |_| ctx.send::<Dismiss>(DismissRequest { ids: vec![id] }, "Couldn't dismiss it")
    });
    ctx.show_toast(toast);
    let window = root.root().and_downcast::<gtk::Window>();
    if let Some(app) = window
        .filter(|w| !w.is_active())
        .and_then(|w| w.application())
    {
        let desktop = gio::Notification::new("Strims");
        desktop.set_body(Some(&text));
        app.send_notification(Some(&format!("notification-{}", n.id)), &desktop);
    }
}
