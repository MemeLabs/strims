// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The player: the picture and its controls, what is playing, and being in
//! its listing while it does.

mod layout;
mod member;
mod pip;
mod renditions;
pub mod site;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::str::FromStr;
use std::time::Duration;

use gst::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_proto::network::v1::directory::directory_frontend_methods::WatchListings;
use strims_proto::network::v1::directory::{
    FrontendWatchListingsRequest, Listing, ListingContentType, NetworkListingsItem, listing,
};
use strims_proto::video::v1::EgressOpenStreamRequest;
use strims_video::text::CueKind;

use self::layout::PageLayout;
use self::member::{Member, Members};
use self::renditions::{Broken, Choice, Decoder, Family, Menu, Trial};
use self::site::Site;
use super::{Ctx, Go, icon_button, images, line, still};
use crate::cues;
use crate::embed::{embed_url, player_url};
use crate::listings::{Listings, format_count};
use crate::media::{Player, Status, soon};
use crate::prefs::Prefs;

const HIDE_CONTROLS_AFTER: Duration = Duration::from_secs(3);
/// How long the first choice of a rendition waits for the listing.
const LISTING_WAIT: Duration = Duration::from_secs(1);
/// How often the captions and the rendition's trial are looked at.
const LOOK: Duration = Duration::from_millis(100);
/// How long the picture keeps a size before a rendition is chosen for it.
const RESIZE_SETTLE: Duration = Duration::from_secs(1);
/// What unmuting gives a volume of nothing.
const UNMUTED: f64 = 0.5;
/// The pixels a notch of the wheel scrolls.
const SCROLL: f64 = 40.0;
/// A picture narrower than this has no room for the volume's slider.
const NARROW: i32 = 480;
/// Between the controls, where there is room.
const SPACING: i32 = 6;
const FILL: &str = "Fill the page with the player";

/// The player. Clones share it.
#[derive(Clone)]
pub struct PlayerView(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    /// The page: the stage, and what is playing under it.
    root: gtk::Box,
    layout: PageLayout,
    /// The picture and its controls, here or in the mini player.
    stage: gtk::Overlay,
    /// The picture and its captions, on the stage or in a window.
    screen: gtk::Overlay,
    picture: gtk::Picture,
    captions: gtk::Label,
    /// The stage's while the picture is in a window.
    away: adw::StatusPage,
    controls: gtk::Box,
    pointer: gtk::EventControllerMotion,
    focus: gtk::EventControllerFocus,
    mini_controls: gtk::Box,
    mini_pointer: gtk::EventControllerMotion,
    mini_focus: gtk::EventControllerFocus,
    /// Why nothing plays, and the button to try again.
    notice: gtk::Box,
    status: gtk::Label,
    retry: gtk::Button,
    spinner: gtk::Widget,
    play: gtk::Button,
    mute: gtk::Button,
    volume: gtk::Scale,
    captions_button: gtk::Button,
    renditions: gtk::MenuButton,
    theater: gtk::ToggleButton,
    fullscreen: gtk::Button,
    logo: gtk::Image,
    title: gtk::Label,
    channel: gtk::Label,
    viewers: gtk::Label,
    runtime: gtk::Label,
    browser: gtk::Button,
    height: gtk::Button,
    item: RefCell<Option<NetworkListingsItem>>,
    playing: RefCell<Option<Playing>>,
    paused: Cell<bool>,
    mini: Cell<bool>,
    /// The menu as it was last built.
    menu: RefCell<Menu>,
    pip: RefCell<Option<gtk::Window>>,
    window: RefCell<Option<(glib::WeakRef<gtk::Window>, glib::SignalHandlerId)>>,
    hide: RefCell<Option<glib::SourceId>>,
    closed: RefCell<Option<Rc<dyn Fn()>>>,
    broken: Broken,
    members: Members,
    decoders: OnceCell<[Decoder; 3]>,
}

/// What is open.
struct Playing {
    network_key: Vec<u8>,
    listing: Listing,
    source: Source,
    _member: Member,
    tasks: Vec<glib::JoinHandle<()>>,
}

enum Source {
    /// A swarm's stream, in one of its renditions.
    Swarm(Box<Swarm>),
    /// Another site's player.
    Site(Site),
    /// What can't play, and why.
    Nothing(String),
}

struct Swarm {
    choice: Choice,
    /// The rendition that plays, and its player.
    plays: Option<(String, Player)>,
    trial: Trial,
    /// The listing said what it has, or had its time to.
    listed: bool,
}

impl Playing {
    fn swarm(&self) -> Option<&Swarm> {
        match &self.source {
            Source::Swarm(s) => Some(s),
            _ => None,
        }
    }

    fn swarm_mut(&mut self) -> Option<&mut Swarm> {
        match &mut self.source {
            Source::Swarm(s) => Some(s),
            _ => None,
        }
    }

    fn player(&self) -> Option<&Player> {
        Some(&self.swarm()?.plays.as_ref()?.1)
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl PlayerView {
    pub fn new(ctx: &Ctx) -> PlayerView {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .hexpand(true)
            .vexpand(true)
            .build();
        let captions = gtk::Label::builder()
            .css_classes(["captions"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .can_target(false)
            .visible(false)
            .build();
        let screen = gtk::Overlay::builder().child(&picture).build();
        screen.add_overlay(&captions);
        let stage = gtk::Overlay::builder()
            .child(&screen)
            .css_classes(["player"])
            .build();
        let away = adw::StatusPage::builder()
            .icon_name("focus-windows-symbolic")
            .title("Playing in Picture-in-Picture")
            .css_classes(["compact"])
            .build();
        let status = gtk::Label::builder()
            .css_classes(["status"])
            .accessible_role(gtk::AccessibleRole::Alert)
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let retry = gtk::Button::builder()
            .label("Try Again")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        let notice = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        notice.append(&status);
        notice.append(&retry);
        let spinner = still::spinner();
        spinner.set_visible(false);
        let play = icon_button("media-playback-pause-symbolic", "Pause");
        let mute = icon_button("audio-volume-high-symbolic", "Mute");
        let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
        volume.set_tooltip_text(Some("Volume"));
        volume.set_width_request(110);
        volume.update_property(&[gtk::accessible::Property::Label("Volume")]);
        let renditions = gtk::MenuButton::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("Quality")
            .direction(gtk::ArrowType::Up)
            .css_classes(["flat"])
            .visible(false)
            .build();
        renditions.update_property(&[gtk::accessible::Property::Label("Quality")]);
        let captions_button = icon_button("media-view-subtitles-symbolic", "Captions off");
        captions_button.set_visible(false);
        let pip = icon_button("focus-windows-symbolic", "Picture-in-picture");
        let theater = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("Theater mode (Alt+T)")
            .action_name("win.theater")
            .css_classes(["flat"])
            .build();
        theater.update_property(&[gtk::accessible::Property::Label("Theater mode")]);
        let fullscreen = icon_button("view-fullscreen-symbolic", "Fullscreen (F11)");
        let close = icon_button("window-close-symbolic", "Stop watching");
        let controls = gtk::Box::builder()
            .spacing(SPACING)
            .valign(gtk::Align::End)
            .css_classes(["controls"])
            .visible(false)
            .build();
        let expand = icon_button("adw-external-link-symbolic", "Back to the player");
        let stop = icon_button("window-close-symbolic", "Close");
        let mini_controls = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .css_classes(["mini-controls"])
            .visible(false)
            .build();
        for button in [&expand, &stop] {
            button.set_css_classes(&["osd", "circular"]);
            mini_controls.append(button);
        }
        controls.append(&play);
        controls.append(&mute);
        controls.append(&volume);
        controls.append(&gtk::Box::builder().hexpand(true).build());
        controls.append(&captions_button);
        controls.append(&renditions);
        controls.append(&pip);
        controls.append(&theater);
        controls.append(&fullscreen);
        controls.append(&close);
        for overlay in [spinner.upcast_ref::<gtk::Widget>(), notice.upcast_ref()] {
            screen.add_overlay(overlay);
        }
        for overlay in [&controls, &mini_controls] {
            stage.add_overlay(overlay);
        }

        let logo = gtk::Image::builder()
            .pixel_size(56)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["logo"])
            .build();
        let title = line("", &["title-4"]);
        let channel = line("", &[]);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text.append(&title);
        text.append(&channel);
        let viewers = gtk::Label::builder()
            .css_classes(["stat", "title-4"])
            .build();
        let runtime = gtk::Label::builder()
            .css_classes(["muted", "numeric"])
            .build();
        let browser = icon_button("adw-external-link-symbolic", "Open in Browser");
        browser.set_visible(false);
        let height = icon_button("go-bottom-symbolic", FILL);
        for button in [&browser, &height] {
            button.set_valign(gtk::Align::Center);
        }
        let meta = gtk::Box::builder()
            .spacing(14)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(16)
            .build();
        meta.append(&logo);
        meta.append(&text);
        meta.append(&viewers);
        meta.append(&runtime);
        meta.append(&browser);
        meta.append(&height);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_overflow(gtk::Overflow::Hidden);
        let layout = PageLayout::new(&meta);
        root.set_layout_manager(Some(layout.clone()));
        root.add_css_class("player-page");
        root.append(&stage);
        root.append(&meta);

        let view = PlayerView(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            layout,
            stage,
            screen,
            picture,
            captions,
            away,
            controls,
            pointer: gtk::EventControllerMotion::new(),
            focus: gtk::EventControllerFocus::new(),
            mini_controls,
            mini_pointer: gtk::EventControllerMotion::new(),
            mini_focus: gtk::EventControllerFocus::new(),
            notice,
            status,
            retry,
            spinner,
            play,
            mute,
            volume,
            captions_button,
            renditions,
            theater,
            fullscreen,
            logo,
            title,
            channel,
            viewers,
            runtime,
            browser,
            height,
            item: RefCell::default(),
            playing: RefCell::default(),
            paused: Cell::new(false),
            mini: Cell::new(false),
            menu: RefCell::default(),
            pip: RefCell::default(),
            window: RefCell::default(),
            hide: RefCell::default(),
            closed: RefCell::default(),
            broken: Broken::default(),
            members: Members::default(),
            decoders: OnceCell::new(),
        }));
        view.connect();
        view.connect_page(&meta);
        for button in [&close, &stop] {
            view.on_click(button, |v| {
                // The button goes with the player's page.
                soon(move || v.close());
            });
        }
        view.on_click(&expand, |v| {
            // The mini player goes with the click that is on it.
            soon(move || v.expand());
        });
        view.on_click(&pip, |v| {
            let floats = v.0.pip.borrow().is_some();
            v.set_pip(!floats);
        });
        view
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    pub fn page(&self) -> &gtk::Box {
        &self.0.root
    }

    pub fn is_open(&self) -> bool {
        self.0.playing.borrow().is_some()
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.0.closed.replace(Some(Rc::new(f)));
    }

    /// Takes the stage out of the page, for the mini player to hold.
    pub fn take_stage(&self) -> gtk::Overlay {
        if self.0.stage.parent().is_some_and(|p| p == self.0.root) {
            self.0.root.remove(&self.0.stage);
        }
        self.0.stage.clone()
    }

    /// Puts the stage back in the page, once its holder let it go.
    pub fn return_stage(&self) {
        if self.0.stage.parent().is_none() {
            self.0.root.prepend(&self.0.stage);
        }
    }

    fn on_click(&self, button: &gtk::Button, f: impl Fn(PlayerView) + 'static) {
        let weak = self.weak();
        button.connect_clicked(move |_| {
            if let Some(i) = weak.upgrade() {
                f(PlayerView(i));
            }
        });
    }

    fn connect(&self) {
        let inner = &self.0;
        self.on_click(&inner.play, |v| v.toggle_paused());
        self.on_click(&inner.mute, |v| {
            v.0.ctx.set_prefs(|p| {
                p.muted = !is_muted(p);
                if !p.muted && p.volume <= 0.0 {
                    p.volume = UNMUTED;
                }
            });
        });
        // The button goes with its click.
        self.on_click(&inner.retry, |v| soon(move || v.retry()));
        self.on_click(&inner.captions_button, |v| v.next_captions());
        self.on_click(&inner.fullscreen, |v| {
            let _ = v.0.fullscreen.activate_action("win.fullscreen", None);
        });
        let weak = self.weak();
        inner.ctx.prefs.watch(&inner.stage, move |p| {
            if let Some(i) = weak.upgrade() {
                PlayerView(i).show_volume(p);
            }
        });
        let weak = self.weak();
        inner.volume.connect_change_value(move |_, _, value| {
            if let Some(i) = weak.upgrade() {
                i.ctx.set_prefs(|p| {
                    p.volume = value.clamp(0.0, 1.0);
                    p.muted = p.volume <= 0.0;
                });
                PlayerView(i).show_controls();
            }
            glib::Propagation::Proceed
        });
        let weak = self.weak();
        inner.renditions.connect_active_notify(move |_| {
            let weak = weak.clone();
            // Out of the menu's own change.
            soon(move || {
                if let Some(i) = weak.upgrade() {
                    let view = PlayerView(i);
                    view.show_renditions();
                    view.show_controls();
                }
            });
        });
        inner.controls.add_controller(inner.pointer.clone());
        inner
            .mini_controls
            .add_controller(inner.mini_pointer.clone());
        for (controls, focus) in [
            (&inner.controls, &inner.focus),
            (&inner.mini_controls, &inner.mini_focus),
        ] {
            let weak = self.weak();
            focus.connect_enter(move |_| {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).show_controls();
                }
            });
            controls.add_controller(focus.clone());
        }
        let motion = gtk::EventControllerMotion::new();
        // Before a site's page takes it.
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak();
        let at = Cell::new((0.0, 0.0));
        motion.connect_motion(move |_, x, y| {
            // Relayouts report motion without any.
            if at.replace((x, y)) != (x, y)
                && let Some(i) = weak.upgrade()
            {
                PlayerView(i).show_controls();
            }
        });
        let weak = self.weak();
        motion.connect_leave(move |_| {
            if let Some(i) = weak.upgrade()
                && !i.renditions.is_active()
            {
                PlayerView(i).hide_controls();
            }
        });
        inner.stage.add_controller(motion);
        let click = gtk::GestureClick::new();
        let weak = self.weak();
        click.connect_released(move |_, presses, _, _| {
            if let Some(i) = weak.upgrade().filter(|i| presses == 2 && !i.mini.get()) {
                if i.pip.borrow().is_some() {
                    // It takes the window this click is on apart.
                    soon(move || PlayerView(i).set_pip(false));
                } else {
                    let _ = i.stage.activate_action("win.fullscreen", None);
                }
            }
        });
        inner.picture.add_controller(click);
        let weak = self.weak();
        inner.stage.connect_root_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                PlayerView(i).follow_window();
            }
        });

        let weak = self.weak();
        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(i) => {
                PlayerView(i).show_runtime();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    fn connect_page(&self, meta: &gtk::Box) {
        let inner = &self.0;
        self.on_click(&inner.browser, |v| {
            let playing = v.0.playing.borrow();
            if let Some(url) = playing.as_ref().and_then(|p| embed_url(&p.listing)) {
                super::open_uri(&v.0.browser, &url);
            }
        });
        self.on_click(&inner.height, |v| {
            let full = !v.0.layout.is_full();
            v.set_full(full);
        });
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak();
        scroll.connect_scroll(move |_, _, by| {
            let Some(i) = weak.upgrade().filter(|i| !i.pointer.contains_pointer()) else {
                return glib::Propagation::Proceed;
            };
            #[allow(clippy::cast_possible_truncation)]
            if i.layout.scroll((by * SCROLL) as i32) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        inner.root.add_controller(scroll);
        let focus = gtk::EventControllerFocus::new();
        let layout = inner.layout.clone();
        focus.connect_enter(move |_| {
            layout.scroll(i32::MAX);
        });
        meta.add_controller(focus);
    }

    fn set_full(&self, full: bool) {
        self.0.layout.set_full(full);
        let (icon, tip) = if full {
            ("go-top-symbolic", "Fit the player to the picture")
        } else {
            ("go-bottom-symbolic", FILL)
        };
        self.0.height.set_icon_name(icon);
        name(&self.0.height, tip);
    }

    /// Follows whether the window the stage is in is fullscreen.
    fn follow_window(&self) {
        let window = self.0.stage.root().and_downcast::<gtk::Window>();
        let old = self.0.window.take();
        if let Some((old, id)) = old
            && let Some(old) = old.upgrade()
        {
            old.disconnect(id);
        }
        let Some(window) = window else { return };
        let weak = self.weak();
        let show = move |on: bool| {
            let Some(i) = weak.upgrade() else { return };
            let (icon, tip) = if on {
                ("view-restore-symbolic", "Exit fullscreen (F11)")
            } else {
                ("view-fullscreen-symbolic", "Fullscreen (F11)")
            };
            i.fullscreen.set_icon_name(icon);
            name(&i.fullscreen, tip);
            i.theater.set_visible(!on);
        };
        show(window.is_fullscreen());
        let id = window.connect_fullscreened_notify(move |w| show(w.is_fullscreen()));
        self.0.window.replace(Some((window.downgrade(), id)));
    }

    fn show_volume(&self, p: &Prefs) {
        let volume = if is_muted(p) { 0.0 } else { p.volume };
        let mute = &self.0.mute;
        mute.set_icon_name(volume_icon(volume));
        name(mute, if volume > 0.0 { "Mute" } else { "Unmute" });
        if let Some(player) = self.0.playing.borrow().as_ref().and_then(Playing::player) {
            player.set_volume(p.volume, is_muted(p));
        }
        if (self.0.volume.value() - volume).abs() > 0.001 {
            self.0.volume.set_value(volume);
        }
    }

    /// Whether the player is the small one over another page: only closing
    /// and expanding it are offered there.
    pub fn set_mini(&self, mini: bool) {
        if self.0.mini.replace(mini) == mini {
            return;
        }
        self.hide_controls();
        self.show_status();
        self.has_controls();
    }

    /// Goes back to the page of what plays.
    fn expand(&self) {
        let to = self.0.playing.borrow().as_ref().map(|p| Go::Watch {
            network_key: p.network_key.clone(),
            listing: p.listing.clone(),
        });
        if let Some(to) = to {
            self.0.ctx.go(to);
        }
    }

    /// Shows the controls until the pointer rests off them.
    pub fn show_controls(&self) {
        let inner = &self.0;
        inner.stage.set_cursor(None::<&gdk::Cursor>);
        self.reveal(true);
        let weak = self.weak();
        let timer = glib::timeout_add_local_once(HIDE_CONTROLS_AFTER, move || {
            let Some(i) = weak.upgrade() else { return };
            i.hide.take();
            let view = PlayerView(i);
            if view.in_use() {
                view.show_controls();
            } else {
                view.hide_controls();
                if view
                    .0
                    .playing
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.swarm().is_some())
                {
                    view.0.stage.set_cursor_from_name(Some("none"));
                }
            }
        });
        if let Some(old) = inner.hide.replace(Some(timer)) {
            old.remove();
        }
    }

    fn hide_controls(&self) {
        if let Some(timer) = self.0.hide.take() {
            timer.remove();
        }
        self.reveal(false);
    }

    /// Hidden controls stay in the way of the Tab key, which shows them.
    fn reveal(&self, on: bool) {
        for controls in [&self.0.controls, &self.0.mini_controls] {
            controls.set_opacity(if on { 1.0 } else { 0.0 });
            controls.set_can_target(on);
        }
    }

    /// Whether the viewer is at the controls.
    fn in_use(&self) -> bool {
        let inner = &self.0;
        let window = inner.controls.root().and_downcast::<gtk::Window>();
        let typing = window.is_some_and(|w| gtk::prelude::GtkWindowExt::gets_focus_visible(&w));
        inner.paused.get()
            || inner.renditions.is_active()
            || inner.pointer.contains_pointer()
            || inner.mini_pointer.contains_pointer()
            || (typing && (inner.focus.contains_focus() || inner.mini_focus.contains_focus()))
    }

    /// The app's controls are for swarms' streams: a site's player has its
    /// own.
    fn has_controls(&self) {
        let swarm = self
            .0
            .playing
            .borrow()
            .as_ref()
            .is_some_and(|p| p.swarm().is_some());
        let mini = self.0.mini.get();
        self.0.controls.set_visible(swarm && !mini);
        self.0.mini_controls.set_visible(mini && self.is_open());
    }

    /// Puts the picture in a window of its own, or back.
    fn set_pip(&self, on: bool) {
        let inner = &self.0;
        let window = inner.pip.take();
        if let Some(window) = window {
            if let Some(content) = window.child().and_downcast::<gtk::WindowHandle>()
                && let Some(overlay) = content.child().and_downcast::<gtk::Overlay>()
            {
                overlay.set_child(gtk::Widget::NONE);
            }
            window.destroy();
            if self
                .0
                .playing
                .borrow()
                .as_ref()
                .is_none_or(|p| p.swarm().is_some())
            {
                inner.stage.set_child(Some(&inner.screen));
            }
        }
        if !on {
            return;
        }
        inner.stage.set_child(Some(&inner.away));
        let overlay = gtk::Overlay::builder()
            .child(&inner.screen)
            .css_classes(["player"])
            .build();
        let back = icon_button("adw-external-link-symbolic", "Back to the player");
        back.set_css_classes(&["osd", "circular"]);
        back.set_halign(gtk::Align::End);
        back.set_valign(gtk::Align::Start);
        self.on_click(&back, |v| {
            soon(move || v.set_pip(false));
        });
        let hover = gtk::EventControllerMotion::new();
        hover
            .bind_property("contains-pointer", &back, "visible")
            .sync_create()
            .build();
        overlay.add_controller(hover);
        overlay.add_overlay(&back);
        let window = pip::window(&overlay);
        let weak = self.weak();
        window.connect_close_request(move |_| {
            let weak = weak.clone();
            soon(move || {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).set_pip(false);
                }
            });
            glib::Propagation::Stop
        });
        let gone = window.downgrade();
        inner.root.connect_destroy(move |_| {
            if let Some(window) = gone.upgrade() {
                window.destroy();
            }
        });
        inner.pip.replace(Some(window.clone()));
        window.present();
    }

    fn next_captions(&self) {
        let kinds = self.kinds();
        let shown = cues::shown(self.0.ctx.prefs.get().captions, &kinds);
        let next = cues::next(shown, &kinds);
        self.0.ctx.set_prefs(|p| p.captions = next);
        self.show_captions();
    }

    fn kinds(&self) -> Vec<CueKind> {
        let playing = self.0.playing.borrow();
        let player = playing.as_ref().and_then(Playing::player);
        player.map(|p| p.cues().kinds()).unwrap_or_default()
    }

    fn show_captions(&self) {
        let inner = &self.0;
        let kinds = self.kinds();
        let shown = cues::shown(inner.ctx.prefs.get().captions, &kinds);
        let button = &inner.captions_button;
        button.set_visible(!kinds.is_empty());
        let tip = match shown {
            Some(CueKind::Subtitles) => "Subtitles",
            Some(CueKind::Captions) => "Captions",
            None => "Captions off",
        };
        if button.tooltip_text().as_deref() != Some(tip) {
            name(button, tip);
        }
        if shown.is_some() {
            button.remove_css_class("dim-label");
        } else {
            button.add_css_class("dim-label");
        }
        let playing = inner.playing.borrow();
        let text = playing.as_ref().and_then(Playing::player).and_then(|p| {
            let at = p.position()?;
            Some(p.cues().text(shown?, at))
        });
        let text = text.unwrap_or_default();
        if inner.captions.label() != text {
            inner.captions.set_label(&text);
        }
        inner.captions.set_visible(!text.is_empty());
    }

    pub fn toggle_paused(&self) {
        let paused = !self.0.paused.get();
        self.0.paused.set(paused);
        if let Some(player) = self.0.playing.borrow().as_ref().and_then(Playing::player) {
            player.set_paused(paused);
        }
        let (icon, tip) = if paused {
            ("media-playback-start-symbolic", "Play")
        } else {
            ("media-playback-pause-symbolic", "Pause")
        };
        self.0.play.set_icon_name(icon);
        name(&self.0.play, tip);
        self.show_status();
    }

    /// Plays a network's listing, unless it is what plays.
    pub fn open(&self, network_key: &[u8], listing: &Listing) {
        let same = self
            .0
            .playing
            .borrow()
            .as_ref()
            .is_some_and(|p| p.network_key == network_key && p.listing == *listing);
        if same {
            return;
        }
        self.leave();
        self.set_full(false);
        self.show_item(None);
        let weak = self.weak();
        let member = self
            .0
            .members
            .enter(&self.0.ctx, network_key, listing, move |id| {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).follow(id);
                }
            });
        let source = self.source(listing);
        let swarm = matches!(source, Source::Swarm(_));
        if let Source::Site(site) = &source {
            self.0.stage.set_child(Some(site.widget()));
        }
        self.0.browser.set_visible(embed_url(listing).is_some());
        self.0.playing.replace(Some(Playing {
            network_key: network_key.to_vec(),
            listing: listing.clone(),
            source,
            _member: member,
            tasks: Vec::new(),
        }));
        if swarm {
            self.look_after();
        }
        self.has_controls();
        self.show_status();
    }

    /// Plays the swarm's stream that is open anew.
    fn retry(&self) {
        let listing = self.0.playing.borrow().as_ref().map(|p| p.listing.clone());
        let Some(listing) = listing else { return };
        let source = self.source(&listing);
        if let Some(p) = self.0.playing.borrow_mut().as_mut() {
            p.source = source;
        }
        if self.0.paused.get() {
            self.toggle_paused();
        }
        let item = self.0.item.borrow().clone();
        if item.is_some() {
            self.show_item(item);
        }
        self.show_status();
    }

    fn source(&self, listing: &Listing) -> Source {
        if let (Some(player), Some(page)) = (player_url(listing), embed_url(listing)) {
            return Source::Site(Site::new(&player, &page));
        }
        let Some(listing::Content::Media(media)) = &listing.content else {
            return Source::Nothing(String::new());
        };
        if !media.mime_type.is_empty() && !renditions::plays(&media.mime_type) {
            return Source::Nothing(format!("Its format is {}", media.mime_type));
        }
        let weak = self.weak();
        let decoder = Rc::new(move |family: Family| {
            let all = weak.upgrade().map(|i| *i.decoders.get_or_init(decoders));
            let at = all.as_ref().and_then(|all| all.get(family as usize));
            at.copied().unwrap_or_default()
        });
        Source::Swarm(Box::new(Swarm {
            choice: Choice::new(media.clone(), decoder, self.0.broken.clone()),
            plays: None,
            trial: Trial::default(),
            listed: false,
        }))
    }

    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        if let Some(p) = self.0.playing.borrow_mut().as_mut() {
            p.tasks.push(glib::spawn_future_local(task));
        }
    }

    /// Follows the listing of what plays.
    fn follow(&self, id: u64) {
        let (api, weak) = (self.0.ctx.api.clone(), self.weak());
        let network_key = self
            .0
            .playing
            .borrow()
            .as_ref()
            .map(|p| p.network_key.clone());
        let Some(network_key) = network_key else {
            return;
        };
        self.spawn(async move {
            let mut events = api.stream::<WatchListings>(FrontendWatchListingsRequest {
                content_types: vec![
                    ListingContentType::Media.into(),
                    ListingContentType::Embed.into(),
                ],
                network_keys: vec![network_key],
                listing_id: id,
            });
            let mut listings = Listings::default();
            while let Some(Ok(e)) = events.next().await {
                listings.apply(e.events);
                let item = listings
                    .watchable()
                    .into_iter()
                    .find(|(_, i)| i.id == id)
                    .map(|(_, i)| i.clone());
                if let (Some(i), Some(item)) = (weak.upgrade(), item) {
                    PlayerView(i).show_item(Some(item));
                }
            }
        });
    }

    /// Picks the swarm's rendition, tries it, and shows its captions, for
    /// as long as it is open.
    fn look_after(&self) {
        let weak = self.weak();
        self.spawn(async move {
            let clock = || Duration::from_micros(glib::monotonic_time().max(0).cast_unsigned());
            let start = clock();
            let mut last = start;
            let mut size = ((0.0, 0.0), start);
            loop {
                let now = clock();
                // A computer that slept waited for nothing.
                let elapsed = now.saturating_sub(last).min(LOOK * 2);
                last = now;
                let Some(i) = weak.upgrade() else { return };
                let view = PlayerView(i);
                let is = view.size();
                if is != size.0 {
                    size = (is, now);
                }
                let held = now.saturating_sub(size.1) >= RESIZE_SETTLE;
                view.look(elapsed, now.saturating_sub(start) >= LISTING_WAIT, held);
                view.show_captions();
                drop(view);
                glib::timeout_future(LOOK).await;
            }
        });
    }

    /// The picture's size in device pixels.
    fn size(&self) -> (f64, f64) {
        let stage = &self.0.stage;
        let scale = f64::from(stage.scale_factor());
        (
            f64::from(stage.width()) * scale,
            f64::from(stage.height()) * scale,
        )
    }

    fn look(&self, elapsed: Duration, waited: bool, held: bool) {
        let size = self.size();
        let width = self.0.stage.width();
        let roomy = width == 0 || width >= NARROW;
        self.0.volume.set_visible(roomy);
        self.0.controls.set_spacing(if roomy { SPACING } else { 0 });
        {
            let mut playing = self.0.playing.borrow_mut();
            let Some(swarm) = playing.as_mut().and_then(Playing::swarm_mut) else {
                return;
            };
            swarm.listed |= waited;
            if swarm.plays.is_none() || held {
                swarm.choice.grow(size);
            }
            // The page isn't laid out yet.
            if swarm.plays.is_none() && !(swarm.listed && size.0 > 0.0) {
                return;
            }
            if let Some((id, player)) = &swarm.plays
                && swarm.choice.on_trial()
                && !self.0.paused.get()
                && !player.has_played()
                && !matches!(*player.status.get(), Status::Ended | Status::Failed(_))
                && let Some((why, codec)) = swarm.trial.look(elapsed, player.given())
            {
                tracing::warn!(id, why, "the rendition doesn't play");
                let id = id.clone();
                swarm.choice.fail(&id, why, codec);
            }
        }
        let shape = self
            .0
            .picture
            .paintable()
            .map_or(0.0, |p| p.intrinsic_aspect_ratio());
        self.0
            .layout
            .set_aspect(if shape > 0.0 { shape } else { 16.0 / 9.0 });
        self.choose();
    }

    /// Plays the rendition the choice is on.
    fn choose(&self) {
        let mut playing = self.0.playing.borrow_mut();
        let Some(p) = playing.as_mut() else { return };
        let network_key = p.network_key.clone();
        let Some(swarm) = p.swarm_mut() else { return };
        let Some((id, uri)) = swarm
            .choice
            .current()
            .map(|r| (r.id.clone(), r.uri.clone()))
        else {
            return;
        };
        let plays = swarm.plays.as_ref().is_some_and(|(plays, _)| *plays == id);
        if plays || swarm.choice.failure().is_some() {
            return;
        }
        // The old player lets go of the picture first.
        swarm.plays = None;
        swarm.trial = Trial::default();
        let player = Player::open(
            &self.0.ctx.api,
            EgressOpenStreamRequest {
                swarm_uri: uri,
                network_keys: vec![network_key],
                mime_type: renditions::UNITS.to_owned(),
            },
            &self.0.picture,
        );
        {
            let prefs = self.0.ctx.prefs.get();
            player.set_volume(prefs.volume, is_muted(&prefs));
        }
        if self.0.paused.get() {
            player.set_paused(true);
        }
        let status = player.status.clone();
        swarm.plays = Some((id.clone(), player));
        drop(playing);
        let weak = self.weak();
        status.watch(&self.0.stage, move |_| {
            let (weak, id) = (weak.clone(), id.clone());
            soon(move || {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).check(&id);
                }
            });
        });
        self.show_renditions();
    }

    /// Leaves the rendition `id` out if its player gave up on it.
    fn check(&self, id: &str) {
        {
            let mut playing = self.0.playing.borrow_mut();
            let swarm = playing.as_mut().and_then(Playing::swarm_mut);
            if let Some(swarm) = swarm
                && let Some((plays, player)) = &swarm.plays
                && plays == id
                && let Status::Failed(why) = &*player.status.get()
            {
                let codec = !player.has_played() && player.is_undecodable();
                swarm.choice.fail(id, why, codec);
            }
        }
        self.choose();
        self.show_renditions();
        self.show_status();
    }

    fn show_status(&self) {
        let playing = self.0.playing.borrow();
        let source = playing.as_ref().map(|p| &p.source);
        let cant = |why: &str| {
            let text = format!("This stream can't play here\n{why}");
            (text.trim_end().to_owned(), false)
        };
        let (text, waiting) = match source {
            Some(Source::Nothing(why)) => cant(why),
            Some(Source::Swarm(s)) => {
                let status = s.plays.as_ref().map(|(_, p)| p.status.get().clone());
                match (s.choice.failure(), status) {
                    (Some(why), _) => cant(why),
                    (None, Some(Status::Ended)) => ("The stream ended".to_owned(), false),
                    (None, Some(Status::Playing)) => (String::new(), false),
                    _ => (String::new(), true),
                }
            }
            Some(Source::Site(_)) | None => (String::new(), false),
        };
        self.0.status.set_label(&text);
        self.0.notice.set_visible(!text.is_empty());
        let swarm = matches!(source, Some(Source::Swarm(_)));
        self.0.retry.set_visible(swarm);
        self.0.spinner.set_visible(waiting && !self.0.paused.get());
    }

    /// What plays and how, a label and a value each; empty when nothing
    /// does.
    pub fn stats(&self) -> Vec<(String, String)> {
        let playing = self.0.playing.borrow();
        let Some(playing) = playing.as_ref() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        let mut row = |name: &str, value: Option<String>| {
            rows.push((name.to_owned(), value.unwrap_or_else(|| "-".to_owned())));
        };
        let secs = |d: Duration| format!("{:.2} s", d.as_secs_f64());
        match &playing.source {
            Source::Site(_) => row("Site", embed_url(&playing.listing)),
            Source::Nothing(why) => row("Error", Some(why.clone())),
            Source::Swarm(swarm) => {
                let stats = playing.player().map(Player::stats).unwrap_or_default();
                let codecs = stats.codecs.join(", ");
                row("Codecs", Some(codecs).filter(|c| !c.is_empty()));
                row("Resolution", stats.size.map(|(w, h)| format!("{w}×{h}")));
                #[allow(clippy::cast_precision_loss)]
                let mbps = |bits: u64| format!("{:.2} Mb/s", bits as f64 / 1e6);
                row("Bitrate", stats.bitrate.map(mbps));
                row("Buffer", stats.buffer.map(secs));
                row("Lag", stats.lag.map(secs));
                let stalls = format!("{}, {:.1} s", stats.stalls, stats.stalled.as_secs_f64());
                row("Stalls", Some(stalls));
                let frames = stats.dropped.zip(stats.rendered);
                row(
                    "Dropped frames",
                    frames
                        .map(|(dropped, rendered)| format!("{dropped} of {}", dropped + rendered)),
                );
                if let Some(why) = swarm.choice.failure() {
                    row("Error", Some(why.to_owned()));
                }
            }
        }
        rows
    }

    /// Shows what the directory says of what plays.
    pub fn show_item(&self, item: Option<NetworkListingsItem>) {
        let snippet = item
            .as_ref()
            .and_then(|i| i.snippet.clone())
            .unwrap_or_default();
        let inner = &self.0;
        for (label, text) in [
            (&inner.title, &snippet.title),
            (&inner.channel, &snippet.channel_name),
        ] {
            label.set_label(text);
            label.set_tooltip_text(Some(text));
        }
        let logo = images::snippet(snippet.channel_logo.as_ref()).or_else(super::monkey);
        inner.logo.set_paintable(logo.as_ref());
        let count = item.as_ref().map(|i| u64::from(i.user_count));
        inner
            .viewers
            .set_label(&count.map(format_count).unwrap_or_default());
        inner.viewers.set_tooltip_text(Some(&format!(
            "{} {}",
            snippet.user_count,
            if snippet.live { "viewers" } else { "views" }
        )));
        if item.as_ref().is_some_and(|i| i.snippet.is_some())
            && let Some(swarm) = inner
                .playing
                .borrow_mut()
                .as_mut()
                .and_then(Playing::swarm_mut)
        {
            swarm.listed = true;
            swarm.choice.list(&snippet);
        }
        inner.item.replace(item);
        self.show_runtime();
        self.show_renditions();
    }

    fn show_runtime(&self) {
        let item = self.0.item.borrow();
        let start = item
            .as_ref()
            .and_then(|i| i.snippet.as_ref())
            .map_or(0, |s| s.start_time);
        let now = still::now();
        let text = if start > 0 {
            runtime(now - start)
        } else {
            String::new()
        };
        self.0.runtime.set_label(&text);
    }

    fn show_renditions(&self) {
        let button = &self.0.renditions;
        // An open menu is the viewer's: it is rebuilt once closed.
        if button.is_active() {
            return;
        }
        let playing = self.0.playing.borrow();
        let swarm = playing.as_ref().and_then(Playing::swarm);
        let menu = swarm.map(|s| s.choice.menu()).unwrap_or_default();
        drop(playing);
        button.set_visible(!menu.options.is_empty());
        if *self.0.menu.borrow() == menu {
            return;
        }
        self.0.menu.replace(menu.clone());
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let auto = gtk::CheckButton::with_label(&menu.auto);
        let options = menu.options.iter().map(|(id, label)| {
            let option = gtk::CheckButton::with_label(label);
            option.set_group(Some(&auto));
            (Some(id.clone()), option)
        });
        let options: Vec<_> = std::iter::once((None, auto.clone()))
            .chain(options)
            .collect();
        for (id, option) in options {
            option.set_active(id == menu.picked);
            let weak = self.weak();
            option.connect_toggled(move |option| {
                let Some(i) = weak.upgrade().filter(|_| option.is_active()) else {
                    return;
                };
                i.renditions.popdown();
                if let Some(swarm) = i.playing.borrow_mut().as_mut().and_then(Playing::swarm_mut) {
                    swarm.choice.pick(id.clone());
                }
                let weak = Rc::downgrade(&i);
                soon(move || {
                    if let Some(i) = weak.upgrade() {
                        let view = PlayerView(i);
                        view.choose();
                        view.show_renditions();
                    }
                });
            });
            list.append(&option);
        }
        button.set_popover(Some(&gtk::Popover::builder().child(&list).build()));
    }

    /// Lets go of what plays.
    fn leave(&self) {
        let inner = &self.0;
        let old = inner.playing.take();
        self.set_pip(false);
        inner.stage.set_child(Some(&inner.screen));
        drop(old);
        if inner.paused.get() {
            self.toggle_paused();
        }
        self.hide_controls();
        self.has_controls();
        self.show_captions();
    }

    /// Stops, and leaves the listing.
    pub fn close(&self) {
        self.leave();
        self.show_status();
        let closed = self.0.closed.borrow().clone();
        if let Some(closed) = closed {
            closed();
        }
    }
}

/// Names a button, by its tooltip too.
fn name(button: &gtk::Button, name: &str) {
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk::accessible::Property::Label(name)]);
}

fn is_muted(p: &Prefs) -> bool {
    p.muted || p.volume <= 0.0
}

fn volume_icon(volume: f64) -> &'static str {
    match volume {
        v if v <= 0.0 => "audio-volume-muted-symbolic",
        v if v <= 1.0 / 3.0 => "audio-volume-low-symbolic",
        v if v <= 2.0 / 3.0 => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

/// What GStreamer has to decode each family of codecs with.
fn decoders() -> [Decoder; 3] {
    let all = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::MARGINAL,
    );
    [Family::H264, Family::Hevc, Family::Av1].map(|family| {
        let Ok(caps) = gst::Caps::from_str(family.caps()) else {
            return Decoder::default();
        };
        let takes = |f: &&gst::ElementFactory| f.can_sink_any_caps(&caps);
        Decoder {
            supported: all.iter().any(|f| takes(&f)),
            hardware: all
                .iter()
                .filter(takes)
                .any(|f| f.metadata("klass").is_some_and(|k| k.contains("Hardware"))),
        }
    })
}

fn runtime(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_times_read_as_clocks() {
        assert_eq!(runtime(59), "0:59");
        assert_eq!(runtime(3_661), "1:01:01");
        assert_eq!(runtime(-5), "0:00");
    }

    #[test]
    fn each_third_of_the_volume_has_an_icon() {
        let icons = [0.0, 0.2, 0.5, 1.0].map(volume_icon);
        let names = ["muted", "low", "medium", "high"];
        for (icon, name) in icons.into_iter().zip(names) {
            assert_eq!(icon, format!("audio-volume-{name}-symbolic"));
        }
    }
}
