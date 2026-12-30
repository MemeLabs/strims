// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The player: the picture and its controls, what is playing, and joining
//! its listing while it does.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_proto::network::v1::directory::directory_frontend_methods::{Join, Part, WatchListings};
use strims_proto::network::v1::directory::{
    FrontendJoinRequest, FrontendPartRequest, FrontendWatchListingsRequest, Listing,
    ListingContentType, ListingQuery, ListingRendition, ListingSnippet, NetworkListingsItem,
    listing, listing_query,
};
use strims_proto::video::v1::EgressOpenStreamRequest;

use super::{Ctx, icon_button, images, line};
use crate::listings::{Listings, embed_url, format_count};
use crate::media::{Player, Status};

const HIDE_CONTROLS_AFTER: Duration = Duration::from_secs(3);
const UNITS_MIME_TYPE: &str = "video/x.strims-units";

/// The player. Clones share it.
#[derive(Clone)]
pub struct PlayerView(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    /// The page: the stage, and what is playing under it.
    root: gtk::Box,
    /// The picture and its controls, here or in the mini player.
    stage: gtk::Overlay,
    picture: gtk::Picture,
    controls: gtk::Box,
    status: gtk::Label,
    spinner: adw::Spinner,
    embed: adw::StatusPage,
    play: gtk::Button,
    mute: gtk::Button,
    renditions: gtk::MenuButton,
    fullscreen: gtk::Button,
    logo: gtk::Image,
    title: gtk::Label,
    channel: gtk::Label,
    viewers: gtk::Label,
    runtime: gtk::Label,
    item: RefCell<Option<NetworkListingsItem>>,
    playing: RefCell<Option<Playing>>,
    paused: Cell<bool>,
    hide: RefCell<Option<glib::SourceId>>,
    closed: RefCell<Option<Rc<dyn Fn()>>>,
}

/// What is open. Dropping it leaves its listing.
struct Playing {
    ctx: Ctx,
    network_key: Vec<u8>,
    listing: Listing,
    swarm_uri: String,
    player: Option<Player>,
    joined: Rc<Cell<Option<u64>>>,
    tasks: Vec<glib::JoinHandle<()>>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        if let Some(id) = self.joined.take() {
            let api = self.ctx.api.clone();
            let network_key = std::mem::take(&mut self.network_key);
            glib::spawn_future_local(async move {
                // It fails if the listing ended first, which leaves it too.
                let _ = api
                    .call::<Part>(FrontendPartRequest { network_key, id })
                    .await;
            });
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
        let stage = gtk::Overlay::builder()
            .child(&picture)
            .css_classes(["player"])
            .build();
        let status = gtk::Label::builder()
            .css_classes(["status"])
            .wrap(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let spinner = adw::Spinner::builder()
            .width_request(48)
            .height_request(48)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let embed = adw::StatusPage::builder()
            .icon_name("web-browser-symbolic")
            .visible(false)
            .build();
        let play = icon_button("media-playback-pause-symbolic", "Pause");
        let mute = icon_button("audio-volume-high-symbolic", "Mute");
        let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
        volume.set_width_request(110);
        volume.update_property(&[gtk::accessible::Property::Label("Volume")]);
        let renditions = gtk::MenuButton::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("Quality")
            .direction(gtk::ArrowType::Up)
            .css_classes(["flat"])
            .visible(false)
            .build();
        let fullscreen = icon_button("view-fullscreen-symbolic", "Fullscreen");
        let close = icon_button("window-close-symbolic", "Stop watching");
        let controls = gtk::Box::builder()
            .spacing(6)
            .valign(gtk::Align::End)
            .css_classes(["controls"])
            .visible(false)
            .build();
        controls.append(&play);
        controls.append(&mute);
        controls.append(&volume);
        controls.append(&gtk::Box::builder().hexpand(true).build());
        controls.append(&renditions);
        controls.append(&fullscreen);
        controls.append(&close);
        for overlay in [
            spinner.upcast_ref::<gtk::Widget>(),
            status.upcast_ref(),
            embed.upcast_ref(),
            controls.upcast_ref(),
        ] {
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
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("player-page");
        root.append(&stage);
        root.append(&meta);

        let view = PlayerView(Rc::new(Inner {
            ctx: ctx.clone(),
            root,
            stage,
            picture,
            controls,
            status,
            spinner,
            embed,
            play,
            mute,
            renditions,
            fullscreen,
            logo,
            title,
            channel,
            viewers,
            runtime,
            item: RefCell::default(),
            playing: RefCell::default(),
            paused: Cell::new(false),
            hide: RefCell::default(),
            closed: RefCell::default(),
        }));
        view.connect(&volume, &close);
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

    fn connect(&self, volume: &gtk::Scale, close: &gtk::Button) {
        let inner = &self.0;
        let weak = self.weak();
        inner.play.connect_clicked(move |_| {
            if let Some(i) = weak.upgrade() {
                PlayerView(i).toggle_paused();
            }
        });
        let ctx = inner.ctx.clone();
        inner
            .mute
            .connect_clicked(move |_| ctx.set_prefs(|p| p.muted = !p.muted));
        let weak = self.weak();
        inner.ctx.prefs.watch(&inner.stage, {
            let volume = volume.clone();
            move |p| {
                if let Some(i) = weak.upgrade() {
                    let (icon, tip) = if p.muted {
                        ("audio-volume-muted-symbolic", "Unmute")
                    } else {
                        ("audio-volume-high-symbolic", "Mute")
                    };
                    i.mute.set_icon_name(icon);
                    i.mute.set_tooltip_text(Some(tip));
                    if let Some(player) =
                        i.playing.borrow().as_ref().and_then(|p| p.player.as_ref())
                    {
                        player.set_volume(p.volume, p.muted);
                    }
                    if !p.muted && (volume.value() - p.volume).abs() > 0.001 {
                        volume.set_value(p.volume);
                    }
                }
            }
        });
        let ctx = inner.ctx.clone();
        volume.connect_change_value(move |_, _, value| {
            ctx.set_prefs(|p| {
                p.volume = value.clamp(0.0, 1.0);
                p.muted = false;
            });
            glib::Propagation::Proceed
        });
        inner.fullscreen.connect_clicked(|b| {
            let _ = b.activate_action("win.fullscreen", None);
        });
        let weak = self.weak();
        close.connect_clicked(move |_| {
            // The button goes with the player's page.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).close();
                }
            });
        });
        let motion = gtk::EventControllerMotion::new();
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
            if let Some(i) = weak.upgrade() {
                i.controls.set_visible(false);
            }
        });
        inner.stage.add_controller(motion);
        let click = gtk::GestureClick::new();
        click.connect_released(|g, presses, _, _| {
            if presses == 2
                && let Some(w) = g.widget()
            {
                let _ = w.activate_action("win.fullscreen", None);
            }
        });
        inner.picture.add_controller(click);

        let weak = self.weak();
        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(i) => {
                PlayerView(i).show_runtime();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    /// Shows the controls until the pointer rests.
    pub fn show_controls(&self) {
        self.0
            .controls
            .set_visible(self.0.playing.borrow().is_some());
        self.0.stage.set_cursor(None::<&gdk::Cursor>);
        let weak = self.weak();
        let timer = glib::timeout_add_local_once(HIDE_CONTROLS_AFTER, move || {
            let Some(i) = weak.upgrade() else { return };
            i.hide.take();
            if !i.paused.get() && !i.renditions.is_active() {
                i.controls.set_visible(false);
                i.stage.set_cursor_from_name(Some("none"));
            }
        });
        if let Some(old) = self.0.hide.replace(Some(timer)) {
            old.remove();
        }
    }

    pub fn toggle_paused(&self) {
        let paused = !self.0.paused.get();
        self.0.paused.set(paused);
        if let Some(player) = self
            .0
            .playing
            .borrow()
            .as_ref()
            .and_then(|p| p.player.as_ref())
        {
            player.set_paused(paused);
        }
        let (icon, tip) = if paused {
            ("media-playback-start-symbolic", "Play")
        } else {
            ("media-playback-pause-symbolic", "Pause")
        };
        self.0.play.set_icon_name(icon);
        self.0.play.set_tooltip_text(Some(tip));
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
        self.0.playing.take();
        if self.0.paused.get() {
            self.toggle_paused();
        }
        self.show_item(None);
        let api = self.0.ctx.api.clone();
        let query = ListingQuery {
            query: Some(listing_query::Query::Listing(listing.clone())),
        };
        let joined = Rc::new(Cell::new(None));
        let join = glib::spawn_future_local({
            let (api, joined, weak) = (api.clone(), joined.clone(), self.weak());
            let network_key = network_key.to_vec();
            async move {
                let req = FrontendJoinRequest {
                    network_key: network_key.clone(),
                    query: Some(query),
                };
                // It plays without the directory counting us in.
                let Ok(res) = api.call::<Join>(req).await else {
                    return;
                };
                joined.set(Some(res.id));
                let mut events = api.stream::<WatchListings>(FrontendWatchListingsRequest {
                    content_types: vec![
                        ListingContentType::Media.into(),
                        ListingContentType::Embed.into(),
                    ],
                    network_keys: vec![network_key],
                    listing_id: res.id,
                });
                let mut listings = Listings::default();
                while let Some(Ok(e)) = events.next().await {
                    listings.apply(e.events);
                    let item = listings
                        .watchable()
                        .into_iter()
                        .find(|(_, i)| i.id == res.id)
                        .map(|(_, i)| i.clone());
                    if let (Some(i), Some(item)) = (weak.upgrade(), item) {
                        PlayerView(i).show_item(Some(item));
                    }
                }
            }
        });
        let swarm_uri = match &listing.content {
            Some(listing::Content::Media(m)) => m.swarm_uri.clone(),
            _ => String::new(),
        };
        self.0.playing.replace(Some(Playing {
            ctx: self.0.ctx.clone(),
            network_key: network_key.to_vec(),
            listing: listing.clone(),
            swarm_uri: String::new(),
            player: None,
            joined,
            tasks: vec![join],
        }));
        match embed_url(listing) {
            Some(url) => self.show_embed(&url),
            None => {
                self.0.embed.set_visible(false);
                self.play(&swarm_uri);
            }
        }
    }

    /// A site's stream plays in the browser, whose session with it is the
    /// user's.
    fn show_embed(&self, url: &str) {
        let open = gtk::Button::builder()
            .label("Open in Browser")
            .css_classes(["pill", "suggested-action"])
            .halign(gtk::Align::Center)
            .build();
        let to = url.to_owned();
        open.connect_clicked(move |b| super::open_uri(b, &to));
        let host = url.split('/').nth(2).unwrap_or_default();
        self.0.embed.set_title("Plays on Another Site");
        self.0
            .embed
            .set_description(Some(&format!("This stream is on {host}")));
        self.0.embed.set_child(Some(&open));
        self.0.embed.set_visible(true);
        self.show_status();
    }

    /// Plays one of the listing's swarms.
    fn play(&self, swarm_uri: &str) {
        let mut playing = self.0.playing.borrow_mut();
        let Some(p) = playing.as_mut().filter(|p| p.swarm_uri != swarm_uri) else {
            return;
        };
        swarm_uri.clone_into(&mut p.swarm_uri);
        p.player = None;
        let player = Player::open(
            &self.0.ctx.api,
            EgressOpenStreamRequest {
                swarm_uri: swarm_uri.to_owned(),
                network_keys: vec![p.network_key.clone()],
                mime_type: UNITS_MIME_TYPE.to_owned(),
            },
            &self.0.picture,
        );
        {
            let prefs = self.0.ctx.prefs.get();
            player.set_volume(prefs.volume, prefs.muted);
        }
        let status = player.status.clone();
        p.player = Some(player);
        drop(playing);
        let weak = self.weak();
        status.watch(&self.0.stage, move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(i) = weak.upgrade() {
                    PlayerView(i).show_status();
                }
            });
        });
        self.show_renditions();
    }

    fn show_status(&self) {
        let playing = self.0.playing.borrow();
        let status = playing
            .as_ref()
            .and_then(|p| p.player.as_ref())
            .map(|p| p.status.get().clone());
        let text = match &status {
            Some(Status::Ended) => "The stream ended".to_owned(),
            Some(Status::Failed(why)) => format!("The stream can't play: {why}"),
            _ => String::new(),
        };
        self.0.status.set_label(&text);
        self.0.status.set_visible(!text.is_empty());
        self.0
            .spinner
            .set_visible(status == Some(Status::Connecting) && !self.0.paused.get());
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
        let now = glib::DateTime::now_utc().map_or(0, |t| t.to_unix());
        let text = if start > 0 {
            runtime(now - start)
        } else {
            String::new()
        };
        self.0.runtime.set_label(&text);
    }

    fn show_renditions(&self) {
        let item = self.0.item.borrow();
        let snippet = item.as_ref().and_then(|i| i.snippet.clone());
        let renditions = snippet.as_ref().map(renditions).unwrap_or_default();
        self.0.renditions.set_visible(renditions.len() > 1);
        if renditions.len() < 2 {
            return;
        }
        let current = self
            .0
            .playing
            .borrow()
            .as_ref()
            .map(|p| p.swarm_uri.clone())
            .unwrap_or_default();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let mut group: Option<gtk::CheckButton> = None;
        for r in renditions {
            let label = if r.frame_rate > 0.0 {
                format!("{}p{:.0}", r.height, r.frame_rate)
            } else {
                format!("{}p", r.height)
            };
            let choice = gtk::CheckButton::with_label(&label);
            choice.set_group(group.as_ref());
            group.get_or_insert_with(|| choice.clone());
            choice.set_active(r.swarm_uri == current);
            let (weak, menu) = (self.weak(), self.0.renditions.downgrade());
            choice.connect_toggled(move |c| {
                if !c.is_active() {
                    return;
                }
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                let (weak, uri) = (weak.clone(), r.swarm_uri.clone());
                glib::idle_add_local_once(move || {
                    if let Some(i) = weak.upgrade() {
                        PlayerView(i).play(&uri);
                    }
                });
            });
            list.append(&choice);
        }
        self.0
            .renditions
            .set_popover(Some(&gtk::Popover::builder().child(&list).build()));
    }

    /// Stops, and leaves the listing.
    pub fn close(&self) {
        self.0.playing.take();
        self.0.embed.set_visible(false);
        self.0.controls.set_visible(false);
        self.show_status();
        let closed = self.0.closed.borrow().clone();
        if let Some(closed) = closed {
            closed();
        }
    }
}

/// The renditions to choose from, the largest first, each swarm once.
fn renditions(snippet: &ListingSnippet) -> Vec<ListingRendition> {
    let mut out: Vec<ListingRendition> = Vec::new();
    for r in &snippet.renditions {
        let units = r.mime_type.split(';').next().map(str::trim) == Some(UNITS_MIME_TYPE);
        let known = out.iter().any(|o| o.swarm_uri == r.swarm_uri);
        if units && !known && r.height > 0 && !r.swarm_uri.is_empty() && out.len() < 16 {
            out.push(r.clone());
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse((r.height, r.bitrate)));
    out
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
    fn renditions_sort_and_foreign_ones_go() {
        let r = |uri: &str, mime: &str, height| ListingRendition {
            swarm_uri: uri.into(),
            mime_type: mime.into(),
            height,
            ..Default::default()
        };
        let units = "video/x.strims-units;codecs=\"avc1.64001f\"";
        let snippet = ListingSnippet {
            renditions: vec![
                r("a", units, 480),
                r("b", units, 1080),
                r("b", units, 1080),
                r("c", "video/mp4", 720),
                r("", units, 720),
            ],
            ..Default::default()
        };
        let uris: Vec<_> = renditions(&snippet)
            .into_iter()
            .map(|r| r.swarm_uri)
            .collect();
        assert_eq!(uris, ["b", "a"]);
        assert_eq!(runtime(59), "0:59");
        assert_eq!(runtime(3_661), "1:01:01");
        assert_eq!(runtime(-5), "0:00");
    }
}
