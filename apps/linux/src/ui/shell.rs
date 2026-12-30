// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A signed-in session: the header, the networks, the directory or the
//! player, and chat.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::network::v1::WatchNetworksRequest;
use strims_proto::network::v1::directory::directory_frontend_methods::{
    WatchAssetBundles, WatchListings,
};
use strims_proto::network::v1::directory::{
    FrontendWatchAssetBundlesRequest, FrontendWatchListingsRequest, Listing, ListingContentType,
};
use strims_proto::network::v1::network_frontend_methods::Watch as WatchNetworks;

use super::chat::Panel;
use super::directory::{self, Filter};
use super::player::PlayerView;
use super::search::Search;
use super::{Ctx, Go, icon_button, invite, logo, monitor, nav, notifications, settings, spawn_for};
use crate::links::{History, Page};
use crate::listings::Listings;
use crate::store::Store;

/// The chat's width beside the content.
const CHAT_WIDTH: f64 = 420.0;
const MIN_CHAT_WIDTH: f64 = 260.0;
/// Narrower than this, the chat covers the directory.
const NARROW: f64 = 768.0;
/// A window less wide than this ratio stacks a stream over the chat.
const TALL: (i32, i32) = (6, 5);
/// The floating mini player's sizes, in a wide and a narrow window.
const MINI: [(i32, i32); 2] = [(320, 180), (240, 135)];
/// The search entry's least widths, in a wide and a narrow window.
const SEARCH_WIDTH: [i32; 2] = [200, 120];
/// Around the floating mini player.
const MINI_MARGIN: i32 = 16;

/// What the window shows of the session, for its title and actions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub title: String,
    /// A stream's page is open.
    pub stream: bool,
    /// The picture covers the window.
    pub picture: bool,
    pub theater: bool,
    pub back: bool,
    pub forward: bool,
}

/// How the window is used now.
#[derive(Clone, Copy, Debug, Default)]
struct Mode {
    /// The window is full screen for the picture alone.
    picture: bool,
    theater: bool,
    full_chat: bool,
    narrow: bool,
    tall: bool,
    /// The chat covers a narrow window's directory.
    chat_over: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// On the player's page.
    Page,
    /// Over the chat.
    Docked,
    /// Over the directory's corner.
    Floating,
}

/// What is where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Arrangement {
    /// The header and the rail.
    bars: bool,
    /// What the directory says of the stream.
    meta: bool,
    chat: bool,
    /// The chat covers the content.
    over: bool,
    /// The chat's pane is all there is.
    fills: bool,
    stage: Stage,
    mini_bar: bool,
}

impl Arrangement {
    /// `on_page` is whether the page is a stream's, `playing` whether one is
    /// open, and `show_chat` the user's choice.
    fn of(mode: Mode, on_page: bool, playing: bool, show_chat: bool) -> Arrangement {
        let Mode { narrow, tall, .. } = mode;
        if mode.picture {
            return Arrangement {
                bars: false,
                meta: false,
                chat: false,
                over: false,
                fills: false,
                stage: Stage::Page,
                mini_bar: false,
            };
        }
        if mode.full_chat {
            return Arrangement {
                bars: false,
                meta: true,
                chat: true,
                over: false,
                fills: true,
                stage: Stage::Page,
                mini_bar: false,
            };
        }
        if on_page {
            let stacked = tall && show_chat;
            return Arrangement {
                bars: !mode.theater,
                meta: !mode.theater && !tall,
                chat: show_chat,
                over: false,
                fills: stacked,
                stage: if stacked { Stage::Docked } else { Stage::Page },
                mini_bar: !tall,
            };
        }
        Arrangement {
            bars: true,
            meta: true,
            chat: if narrow { mode.chat_over } else { show_chat },
            over: narrow,
            fills: false,
            stage: match (playing, show_chat && !narrow) {
                (false, _) => Stage::Page,
                (true, true) => Stage::Docked,
                (true, false) => Stage::Floating,
            },
            mini_bar: !tall && !narrow,
        }
    }
}

/// The session's views. Clones share them.
#[derive(Clone)]
pub struct Shell(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    root: adw::BreakpointBin,
    toolbar: adw::ToolbarView,
    nav: gtk::Widget,
    split: adw::OverlaySplitView,
    /// The pages, and what floats over them.
    content: gtk::Overlay,
    pages: gtk::Stack,
    /// Holds the picture over the chat.
    dock: gtk::Overlay,
    /// Holds the picture over the directory's corner.
    float: gtk::Frame,
    /// Where the picture is.
    stage: Cell<Stage>,
    /// The header's, which a narrow window has no room for.
    home: gtk::Button,
    history_buttons: gtk::Box,
    chat_button: gtk::ToggleButton,
    /// The chat's own button, which closes it or leaves the full window.
    collapse: gtk::Button,
    /// Opens the closed chat, from its edge.
    expand: gtk::Button,
    player: PlayerView,
    chat: Panel,
    filter: Store<Filter>,
    /// The directory's network; it stays the one while a stream plays.
    current: Store<Option<Vec<u8>>>,
    history: RefCell<History>,
    /// What plays, or will once the chat no longer has the whole window.
    stream: RefCell<Option<(Vec<u8>, Listing)>>,
    mode: Cell<Mode>,
    /// The widgets are being set: what they notify of isn't the user's doing.
    arranging: Cell<bool>,
    /// The stream's title and channel.
    named: RefCell<Vec<String>>,
    naming: RefCell<Option<glib::JoinHandle<()>>>,
    status: Store<Status>,
    search: Search,
    settings: RefCell<Option<adw::Dialog>>,
}

impl Shell {
    pub fn new(ctx: &Ctx) -> Shell {
        let filter = Store::<Filter>::default();
        let search = Search::new(ctx, &filter);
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
        let history_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        for (icon, label, action) in [
            ("go-previous-symbolic", "Back", "win.back"),
            ("go-next-symbolic", "Forward", "win.forward"),
        ] {
            let button = icon_button(icon, label);
            button.set_action_name(Some(action));
            history_buttons.append(&button);
        }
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
        main.append(Some("Theater Mode"), Some("win.theater"));
        main.append(Some("Copy Link to This Page"), Some("win.copy-link"));
        main.append(Some("Activity Monitor"), Some("win.monitor"));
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
        header.pack_start(&history_buttons);
        header.set_title_widget(Some(
            &adw::Clamp::builder()
                .maximum_size(300)
                .child(search.widget())
                .build(),
        ));
        header.pack_end(&menu_button);
        header.pack_end(&chat_button);

        let current = Store::default();
        let nav = nav::build(ctx, &current);
        let player = PlayerView::new(ctx);
        let pages = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .hhomogeneous(false)
            .build();
        pages.add_named(&directory::build(ctx, &filter), Some("directory"));
        pages.add_named(player.page(), Some("player"));
        let float = gtk::Frame::builder()
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(MINI_MARGIN)
            .margin_bottom(MINI_MARGIN)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["mini-player"])
            .visible(false)
            .build();
        let expand = icon_button("go-previous-symbolic", "Show chat (Alt+R)");
        expand.set_css_classes(&["osd", "circular", "chat-edge"]);
        expand.set_valign(gtk::Align::Start);
        expand.set_margin_top(8);
        expand.set_margin_start(8);
        expand.set_margin_end(8);
        let chat = Panel::new(ctx);
        chat.mini_bar().set_valign(gtk::Align::End);
        let content = gtk::Overlay::builder().child(&pages).build();
        content.add_overlay(&float);
        content.add_overlay(chat.mini_bar());
        content.add_overlay(&expand);
        let collapse = icon_button("go-next-symbolic", "Hide chat (Alt+R)");
        collapse.set_valign(gtk::Align::Center);
        if let Some(header) = chat.widget().first_child().and_downcast::<gtk::Box>() {
            header.prepend(&collapse);
        }
        // An empty picture gives the dock its shape.
        let dock = gtk::Overlay::builder()
            .child(&gtk::Picture::for_paintable(
                &gtk::gdk::Paintable::new_empty(16, 9),
            ))
            .visible(false)
            .build();
        chat.widget().set_vexpand(true);
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane.append(&dock);
        pane.append(chat.widget());
        let split = adw::OverlaySplitView::builder()
            .content(&content)
            .sidebar(&pane)
            .min_sidebar_width(MIN_CHAT_WIDTH)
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
        let narrow = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW,
            adw::LengthUnit::Sp,
        );
        let tall = adw::BreakpointCondition::new_ratio(
            adw::BreakpointConditionRatioType::MaxAspectRatio,
            TALL.0,
            TALL.1,
        );
        let both = adw::BreakpointCondition::new_and(narrow.clone(), tall.clone());
        // The last whose condition holds is the one in effect.
        let shapes = [
            (narrow, (true, false)),
            (tall, (false, true)),
            (both, (true, true)),
        ]
        .map(|(condition, shape)| (adw::Breakpoint::new(condition), shape));
        for (breakpoint, _) in &shapes {
            root.add_breakpoint(breakpoint.clone());
        }

        let shell = Shell(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            toolbar,
            nav,
            split,
            content,
            pages,
            dock,
            float,
            stage: Cell::new(Stage::Page),
            home,
            history_buttons,
            chat_button,
            collapse,
            expand,
            player,
            chat,
            filter,
            current,
            history: RefCell::default(),
            stream: RefCell::default(),
            mode: Cell::default(),
            arranging: Cell::new(false),
            named: RefCell::default(),
            naming: RefCell::default(),
            status: Store::default(),
            search,
            settings: RefCell::default(),
        }));
        shell.connect();
        let set_shape = |narrow, tall| {
            let with = shell.with();
            move || {
                with(&|s| {
                    s.set_mode(|m| {
                        (m.narrow, m.tall) = (narrow, tall);
                        m.chat_over &= narrow;
                    });
                });
            }
        };
        for (breakpoint, (narrow, tall)) in shapes {
            let set = set_shape(narrow, tall);
            breakpoint.connect_apply(move |_| set());
        }
        // Between two breakpoints there is none in effect.
        let set = set_shape(false, false);
        shell.0.root.connect_current_breakpoint_notify(move |root| {
            if root.current_breakpoint().is_none() {
                set();
            }
        });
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

    pub fn status(&self) -> &Store<Status> {
        &self.0.status
    }

    fn with(&self) -> impl Fn(&dyn Fn(&Shell)) + Clone + 'static {
        let weak = Rc::downgrade(&self.0);
        move |f| {
            if let Some(inner) = weak.upgrade() {
                f(&Shell(inner));
            }
        }
    }

    fn connect(&self) {
        let inner = &self.0;
        let with = self.with();
        inner.home.connect_clicked({
            let ctx = inner.ctx.clone();
            move |_| ctx.go(Go::Directory(None))
        });
        inner.ctx.on_go({
            let with = with.clone();
            move |to| with(&|s| s.go(to.clone()))
        });
        inner.player.on_closed({
            let with = with.clone();
            move || with(&|s| s.stream_closed())
        });
        inner.ctx.prefs.watch(&inner.root, {
            let with = with.clone();
            move |_| with(&|s| s.arrange())
        });
        inner.ctx.networks.watch(&inner.root, {
            let with = with.clone();
            move |_| with(&|s| s.show_status())
        });
        inner.split.connect_show_sidebar_notify({
            let with = with.clone();
            move |split| {
                with(&|s| {
                    if !s.0.arranging.get() {
                        s.show_chat(split.shows_sidebar());
                    }
                });
            }
        });
        for button in [&inner.collapse, &inner.expand] {
            let with = with.clone();
            button.connect_clicked(move |_| {
                with(&|s| {
                    if s.0.mode.get().full_chat {
                        s.set_full_chat(false);
                    } else {
                        s.toggle_chat();
                    }
                });
            });
        }
        inner.chat_button.connect_clicked({
            let with = with.clone();
            move |_| with(&|s| s.toggle_chat())
        });
        for holder in [
            inner.dock.upcast_ref::<gtk::Widget>(),
            inner.float.upcast_ref(),
        ] {
            let click = gtk::GestureClick::new();
            let with = with.clone();
            click.connect_released(move |_, _, _, _| {
                let with = with.clone();
                // It takes the picture this click is on away.
                glib::spawn_future_local(async move { with(&|s| s.show_player()) });
            });
            holder.add_controller(click);
        }
        for (button, forward) in [(8, false), (9, true)] {
            let click = gtk::GestureClick::builder()
                .button(button)
                .propagation_phase(gtk::PropagationPhase::Capture)
                .build();
            let with = with.clone();
            click.connect_pressed(move |click, _, _, _| {
                click.set_state(gtk::EventSequenceState::Claimed);
                with(&|s| if forward { s.forward() } else { s.back() });
            });
            inner.root.add_controller(click);
        }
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
        notifications::watch(&self.0.ctx, &self.0.root);
    }

    fn show_directory(&self) {
        let network = self.0.current.get().clone();
        self.visit(Page::Directory(network));
    }

    /// Shows what plays on its page.
    fn show_player(&self) {
        // Its clicks there are the player's own.
        if self.0.status.get().stream {
            return;
        }
        let stream = self.0.stream.borrow().clone();
        if let Some((network_key, listing)) = stream {
            self.visit(Page::Stream {
                network_key,
                listing,
            });
        }
    }

    fn visit(&self, page: Page) {
        self.0.history.borrow_mut().visit(page);
        self.show_page();
    }

    pub fn back(&self) {
        let went = self.0.history.borrow_mut().back();
        if went {
            self.show_page();
        }
    }

    pub fn forward(&self) {
        let went = self.0.history.borrow_mut().forward();
        if went {
            self.show_page();
        }
    }

    /// Shows the history's current page, plainly.
    fn show_page(&self) {
        let inner = &self.0;
        self.leave_modes();
        let page = inner.history.borrow().current();
        let name = match page {
            Page::Directory(network) => {
                inner.current.update(|c| c.clone_from(&network));
                inner.filter.update(|f| f.network = network);
                self.follow_name(None);
                "directory"
            }
            Page::Stream {
                network_key,
                listing,
            } => {
                inner.stream.replace(Some((network_key, listing)));
                self.follow_name(inner.stream.borrow().as_ref());
                "player"
            }
        };
        self.resume();
        inner.pages.set_visible_child_name(name);
        self.arrange();
        self.show_status();
    }

    /// Plays what there is to play, if it doesn't.
    fn resume(&self) {
        let stream = self.0.stream.borrow().clone();
        if let Some((network_key, listing)) = stream {
            self.0.player.open(&network_key, &listing);
        }
    }

    fn stream_closed(&self) {
        // The chat's window took it; it plays again after.
        if self.0.mode.get().full_chat {
            return;
        }
        self.0.stream.take();
        if self.0.status.get().stream {
            self.show_directory();
        } else {
            self.arrange();
        }
    }

    /// Follows the title and channel of the stream whose page shows.
    fn follow_name(&self, stream: Option<&(Vec<u8>, Listing)>) {
        self.0.named.take();
        let task = stream.cloned().map(|(network_key, listing)| {
            let (api, with) = (self.0.ctx.api.clone(), self.with());
            glib::spawn_future_local(async move {
                let mut events = api.stream::<WatchListings>(FrontendWatchListingsRequest {
                    content_types: vec![
                        ListingContentType::Media.into(),
                        ListingContentType::Embed.into(),
                    ],
                    network_keys: vec![network_key.clone()],
                    ..Default::default()
                });
                let mut listings = Listings::default();
                while let Some(Ok(e)) = events.next().await {
                    listings.apply(e.events);
                    let snippet = listings
                        .watchable()
                        .into_iter()
                        .find(|(n, i)| n.key == network_key && i.listing.as_ref() == Some(&listing))
                        .and_then(|(_, i)| i.snippet.as_ref());
                    let Some(snippet) = snippet else { continue };
                    with(&|s| {
                        s.0.named
                            .replace(vec![snippet.title.clone(), snippet.channel_name.clone()]);
                        s.show_status();
                    });
                }
            })
        });
        if let Some(old) = self.0.naming.replace(task) {
            old.abort();
        }
    }

    fn show_status(&self) {
        let inner = &self.0;
        let history = inner.history.borrow();
        let page = history.current();
        let mut title = match &page {
            Page::Directory(network) => {
                let networks = inner.ctx.networks.get();
                let network = network.as_ref().and_then(|k| networks.by_key(k));
                vec![
                    "Directory".to_owned(),
                    network.map(|n| n.name.clone()).unwrap_or_default(),
                ]
            }
            Page::Stream { .. } => inner.named.borrow().clone(),
        };
        title.push("Strims".to_owned());
        title.retain(|t| !t.is_empty());
        let status = Status {
            title: title.join(" - "),
            stream: matches!(page, Page::Stream { .. }),
            picture: inner.mode.get().picture,
            theater: inner.mode.get().theater,
            back: history.can_go_back(),
            forward: history.can_go_forward(),
        };
        let changed = *inner.status.get() != status;
        if changed {
            inner.status.update(|s| *s = status);
        }
    }

    fn set_mode(&self, f: impl FnOnce(&mut Mode)) {
        let mut mode = self.0.mode.get();
        f(&mut mode);
        self.0.mode.set(mode);
        self.arrange();
        self.show_status();
    }

    /// Ends the modes a page is left with, and the window's full screen if
    /// it was for the picture.
    fn leave_modes(&self) {
        self.leave_picture();
        self.0.mode.set(Mode {
            theater: false,
            full_chat: false,
            ..self.0.mode.get()
        });
    }

    fn leave_picture(&self) {
        let mode = self.0.mode.get();
        self.0.mode.set(Mode {
            picture: false,
            ..mode
        });
        if mode.picture
            && let Some(window) = self.0.root.root().and_downcast::<gtk::Window>()
        {
            window.unfullscreen();
        }
    }

    /// Puts everything where the mode has it.
    fn arrange(&self) {
        let inner = &self.0;
        let mode = inner.mode.get();
        let (show_chat, left) = {
            let prefs = inner.ctx.prefs.get();
            (prefs.show_chat, prefs.chat_left)
        };
        let on_page = matches!(inner.history.borrow().current(), Page::Stream { .. });
        let a = Arrangement::of(mode, on_page, inner.player.is_open(), show_chat);
        let was_arranging = inner.arranging.replace(true);

        inner.toolbar.set_reveal_top_bars(a.bars);
        inner.nav.set_visible(a.bars);
        inner.home.set_visible(!mode.narrow);
        inner.history_buttons.set_visible(!mode.narrow);
        let [wide, narrow] = SEARCH_WIDTH;
        let search = if mode.narrow { narrow } else { wide };
        inner.search.widget().set_width_request(search);
        if let Some(meta) = inner.player.page().last_child() {
            meta.set_visible(a.meta);
        }

        self.place(a.stage, mode.narrow);
        let split = &inner.split;
        split.set_sidebar_position(if left {
            gtk::PackType::Start
        } else {
            gtk::PackType::End
        });
        // Its gestures and Escape are for a chat over the content.
        split.set_enable_show_gesture(a.over);
        split.set_enable_hide_gesture(a.over);
        split.set_collapsed(a.over);
        split.set_max_sidebar_width(if a.fills { 10_000.0 } else { CHAT_WIDTH });
        split.set_sidebar_width_fraction(if a.fills { 1.0 } else { 0.4 });
        split.set_show_sidebar(a.chat);
        inner.content.set_visible(!a.fills);
        inner.chat_button.set_active(a.chat);

        inner.expand.set_visible(!a.chat && !mode.picture);
        inner.expand.set_halign(if left {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
        inner.expand.set_icon_name(if left {
            "go-next-symbolic"
        } else {
            "go-previous-symbolic"
        });
        let (icon, label) = match (mode.full_chat, a.fills, left) {
            (true, ..) => ("view-restore-symbolic", "Leave full-window chat (Alt+C)"),
            (_, true, _) => ("go-down-symbolic", "Hide chat (Alt+R)"),
            (.., true) => ("go-previous-symbolic", "Hide chat (Alt+R)"),
            _ => ("go-next-symbolic", "Hide chat (Alt+R)"),
        };
        inner.collapse.set_icon_name(icon);
        inner.collapse.set_tooltip_text(Some(label));
        inner
            .collapse
            .update_property(&[gtk::accessible::Property::Label(label)]);
        // On the side the chat closes from.
        if let Some(header) = inner.collapse.parent().and_downcast::<gtk::Box>() {
            let collapse = inner.collapse.upcast_ref::<gtk::Widget>();
            let last = header.last_child().filter(|l| left && l != collapse);
            if !left || last.is_some() {
                header.reorder_child_after(collapse, last.as_ref());
            }
        }

        let mini_bar = inner.chat.mini_bar();
        mini_bar.set_visible(a.mini_bar);
        // Its first chat is the one furthest from the chat's pane.
        mini_bar.set_direction(if left {
            gtk::TextDirection::Rtl
        } else {
            gtk::TextDirection::Ltr
        });
        // It ends beside the floating picture, at the right of either
        // direction's row.
        let beside = match a.stage {
            Stage::Floating => MINI[0].0 + 2 * MINI_MARGIN,
            _ => 0,
        };
        mini_bar.set_margin_start(if left { beside } else { 0 });
        mini_bar.set_margin_end(if left { 0 } else { beside });
        inner.arranging.set(was_arranging);
    }

    /// Puts the picture where `at` says.
    fn place(&self, at: Stage, narrow: bool) {
        let Inner {
            player,
            dock,
            float,
            pages,
            ..
        } = &*self.0;
        let (width, height) = if narrow { MINI[1] } else { MINI[0] };
        float.set_size_request(width, height);
        // Moving it ends a drag on its controls and takes their focus.
        let was = self.0.stage.replace(at);
        if was == at {
            return;
        }
        let stage = player.take_stage();
        match was {
            Stage::Docked => dock.remove_overlay(&stage),
            Stage::Floating => float.set_child(gtk::Widget::NONE),
            Stage::Page => {}
        }
        match at {
            Stage::Docked => dock.add_overlay(&stage),
            Stage::Floating => float.set_child(Some(&stage)),
            Stage::Page => player.return_stage(),
        }
        dock.set_visible(at == Stage::Docked);
        float.set_visible(at == Stage::Floating);
        if at == Stage::Floating {
            pages.add_css_class("under-mini");
        } else {
            pages.remove_css_class("under-mini");
        }
    }

    pub fn go(&self, to: Go) {
        let inner = &self.0;
        match to {
            Go::Directory(network) => self.visit(Page::Directory(network)),
            Go::Watch {
                network_key,
                listing,
            } => self.visit(Page::Stream {
                network_key,
                listing,
            }),
            Go::Whisper { peer_key, alias } => {
                self.leave_picture();
                self.arrange();
                self.show_status();
                if !inner.split.shows_sidebar() {
                    self.show_chat(true);
                }
                inner.chat.open_whispers(peer_key, &alias);
            }
            Go::Invite(code) => invite::show(&inner.ctx, &code),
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

    /// Covers the window with the picture alone, if one plays, or no
    /// longer; the window's own full screen is the caller's.
    pub fn set_fullscreen(&self, on: bool) {
        if !on {
            self.set_mode(|m| m.picture = false);
        } else if self.0.player.is_open() {
            let theater = self.0.mode.get().theater;
            self.show_player();
            self.set_mode(|m| (m.picture, m.theater) = (true, theater));
        }
    }

    /// Hides all but the picture and the chat, on a stream's page.
    pub fn toggle_theater(&self) {
        if self.0.mode.get().full_chat {
            self.set_full_chat(false);
        }
        if self.0.status.get().stream {
            self.set_mode(|m| m.theater = !m.theater);
        }
    }

    pub fn toggle_chat(&self) {
        let mode = self.0.mode.get();
        if mode.full_chat {
            self.set_full_chat(false);
            self.show_chat(false);
        } else if !mode.picture {
            self.show_chat(!self.0.split.shows_sidebar());
        }
    }

    /// Shows the chat or hides it, and keeps the choice unless it covers a
    /// narrow window.
    fn show_chat(&self, show: bool) {
        if self.0.split.is_collapsed() {
            self.set_mode(|m| m.chat_over = show);
        } else {
            self.0.ctx.set_prefs(|p| p.show_chat = show);
        }
    }

    pub fn swap_chat(&self) {
        self.0.ctx.set_prefs(|p| p.chat_left = !p.chat_left);
    }

    pub fn toggle_full_chat(&self) {
        self.set_full_chat(!self.0.mode.get().full_chat);
    }

    /// Gives the chat the whole window, what plays stopping while it has it.
    fn set_full_chat(&self, on: bool) {
        if on {
            let theater = self.0.mode.get().theater;
            self.leave_modes();
            self.set_mode(|m| (m.full_chat, m.theater) = (true, theater));
            if self.0.player.is_open() {
                self.0.player.close();
            }
        } else {
            self.set_mode(|m| m.full_chat = false);
            self.resume();
        }
        self.arrange();
    }

    /// Copies the page's link.
    pub fn copy_link(&self) {
        let link = self.0.history.borrow().current().link();
        if let Some(link) = link {
            self.0.root.clipboard().set_text(&link);
            self.0.ctx.toast("Link copied to the clipboard");
        }
    }

    pub fn show_monitor(&self) {
        monitor::show(&self.0.ctx, &self.0.root, Rc::new(Vec::new));
    }

    pub fn focus_search(&self) {
        self.0.search.focus();
    }

    /// Leaves the rooms and what plays, as the session ends.
    pub fn close(&self) {
        self.follow_name(None);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> impl Iterator<Item = (Mode, bool, bool, bool)> {
        (0..512_u32).map(|bits| {
            let bit = |i: u32| bits & (1 << i) != 0;
            let mode = Mode {
                picture: bit(0),
                theater: bit(1),
                full_chat: bit(2),
                narrow: bit(3),
                tall: bit(4),
                chat_over: bit(5),
            };
            (mode, bit(6), bit(7), bit(8))
        })
    }

    #[test]
    fn something_always_shows() {
        for (mode, on_page, playing, show_chat) in modes() {
            let a = Arrangement::of(mode, on_page, playing, show_chat);
            let given = format!("{mode:?} {on_page} {playing} {show_chat}: {a:?}");
            assert!(a.chat || !a.fills, "an empty window: {given}");
            assert!(
                a.stage != Stage::Docked || (a.chat && !a.over),
                "docked on a hidden chat: {given}"
            );
            assert!(!(a.over && a.fills), "{given}");
            if on_page && a.fills && !mode.full_chat {
                assert_eq!(a.stage, Stage::Docked, "no picture: {given}");
            }
        }
    }

    #[test]
    fn the_mini_chats_bar_has_no_place_in_small_windows() {
        let bar = |narrow, tall, on_page| {
            let mode = Mode {
                narrow,
                tall,
                ..Mode::default()
            };
            Arrangement::of(mode, on_page, on_page, true).mini_bar
        };
        assert!(bar(false, false, false) && bar(true, false, true));
        let theater = Mode {
            theater: true,
            ..Mode::default()
        };
        assert!(Arrangement::of(theater, true, true, true).mini_bar);
        assert!(!bar(true, false, false) && !bar(false, true, false) && !bar(false, true, true));
    }
}
