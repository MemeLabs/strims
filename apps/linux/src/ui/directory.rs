// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The grid of what is on.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk::prelude::*;
use strims_proto::network::v1::directory::directory_frontend_methods::WatchListings;
use strims_proto::network::v1::directory::{
    FrontendWatchListingsRequest, ListingContentType, ListingSnippetImage, NetworkListingsItem,
};

use super::{Ctx, Go, images, line, spawn_for};
use crate::listings::{Listings, format_count, matches};
use crate::store::Store;

/// A tile's width, and its picture's height at 16:9.
const TILE: (i32, i32) = (256, 144);

/// What of the directory shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// One network's listings; `None` shows all.
    pub network: Option<Vec<u8>>,
    pub query: String,
}

type Id = (u64, u64);

struct Tile {
    child: gtk::FlowBoxChild,
    thumbnail: gtk::Picture,
    logo: gtk::Image,
    viewers: gtk::Label,
    title: gtk::Label,
    channel: gtk::Label,
    count: gtk::Label,
    /// The pictures it shows.
    images: RefCell<Option<[Option<ListingSnippetImage>; 2]>>,
}

/// The directory page.
pub fn build(ctx: &Ctx, filter: &Store<Filter>) -> gtk::Widget {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(8)
        .column_spacing(12)
        .row_spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .valign(gtk::Align::Start)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&grid)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let quiet = adw::StatusPage::builder()
        .icon_name("video-display-symbolic")
        .title("Nothing On")
        .description("Streams on your networks show here")
        .build();
    let buttons = gtk::Box::builder()
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    for (label, page) in [
        ("Create Network", "network-create"),
        ("Join with Invite", "network-join"),
    ] {
        let b = gtk::Button::builder()
            .label(label)
            .css_classes(["pill"])
            .build();
        let ctx = ctx.clone();
        b.connect_clicked(move |_| ctx.go(Go::Settings(page)));
        buttons.append(&b);
    }
    let welcome = adw::StatusPage::builder()
        .icon_name("network-workgroup-symbolic")
        .title("Welcome to Strims")
        .description("Streams and chat are shared on networks. Make one of your own, or join a friend's with their invite.")
        .child(&buttons)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroll, Some("grid"));
    stack.add_named(&quiet, Some("quiet"));
    stack.add_named(&welcome, Some("welcome"));

    let listings = Store::<Listings>::default();
    let api = ctx.api.clone();
    spawn_for(&stack, {
        let listings = listings.clone();
        async move {
            let mut events = api.stream::<WatchListings>(FrontendWatchListingsRequest {
                content_types: vec![
                    ListingContentType::Media.into(),
                    ListingContentType::Embed.into(),
                ],
                ..Default::default()
            });
            while let Some(Ok(e)) = events.next().await {
                listings.update(|l| l.apply(e.events));
            }
        }
    });

    let draw: Rc<dyn Fn()> = Rc::new({
        let (ctx, filter, listings) = (ctx.clone(), filter.clone(), listings.clone());
        let tiles = RefCell::new(BTreeMap::<Id, Tile>::new());
        let shown = RefCell::new(Vec::<Id>::new());
        let stack = stack.downgrade();
        move || {
            let Some(stack) = stack.upgrade() else { return };
            let (listings, filter) = (listings.get(), filter.get());
            let on: Vec<_> = listings
                .watchable()
                .into_iter()
                .filter(|(n, i)| {
                    filter.network.as_ref().is_none_or(|k| *k == n.key) && matches(i, &filter.query)
                })
                .collect();
            let ids: Vec<Id> = on.iter().map(|(n, i)| (n.id, i.id)).collect();
            let mut tiles = tiles.borrow_mut();
            tiles.retain(|id, _| ids.contains(id));
            for (id, (network, item)) in ids.iter().zip(&on) {
                let tile = tiles.entry(*id).or_insert_with(|| {
                    let go = Go::Watch {
                        network_key: network.key.clone(),
                        listing: item.listing.clone().unwrap_or_default(),
                    };
                    let ctx = ctx.clone();
                    Tile::new(move || ctx.go(go.clone()))
                });
                tile.show(item);
            }
            if *shown.borrow() != ids {
                super::clear_flow(&grid);
                for tile in ids.iter().filter_map(|id| tiles.get(id)) {
                    grid.append(&tile.child);
                }
                shown.replace(ids);
            }
            let page = match (on.is_empty(), ctx.networks.get().is_empty()) {
                (false, _) => "grid",
                (true, true) => "welcome",
                (true, false) => "quiet",
            };
            if !filter.query.is_empty() {
                quiet.set_title("Nothing Found");
                quiet.set_description(Some("No stream matches the search"));
            } else {
                quiet.set_title("Nothing On");
                quiet.set_description(Some("Streams on your networks show here"));
            }
            stack.set_visible_child_name(page);
        }
    });
    listings.watch(&stack, {
        let draw = draw.clone();
        move |_| draw()
    });
    filter.watch(&stack, {
        let draw = draw.clone();
        move |_| draw()
    });
    ctx.networks.watch(&stack, move |_| draw());
    stack.upcast()
}

impl Tile {
    fn new(open: impl Fn() + 'static) -> Tile {
        let thumbnail = gtk::Picture::builder()
            .css_classes(["thumbnail"])
            .content_fit(gtk::ContentFit::Cover)
            .width_request(TILE.0)
            .height_request(TILE.1)
            .build();
        let viewers = gtk::Label::builder()
            .css_classes(["viewers"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .build();
        let top = gtk::Overlay::builder().child(&thumbnail).build();
        top.add_overlay(&viewers);
        let logo = gtk::Image::builder()
            .pixel_size(40)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["logo"])
            .valign(gtk::Align::Center)
            .build();
        let title = line("", &["heading"]);
        let channel = line("", &["muted"]);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text.append(&title);
        text.append(&channel);
        let count = gtk::Label::builder()
            .css_classes(["count"])
            .valign(gtk::Align::Center)
            .build();
        let bottom = gtk::Box::builder()
            .spacing(10)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(10)
            .margin_end(10)
            .build();
        bottom.append(&logo);
        bottom.append(&text);
        bottom.append(&count);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&top);
        content.append(&bottom);
        let button = gtk::Button::builder()
            .child(&content)
            .css_classes(["card", "tile"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        button.connect_clicked(move |_| open());
        // A tile asks for one width, whatever its picture's.
        let clamp = adw::Clamp::builder()
            .maximum_size(TILE.0)
            .child(&button)
            .build();
        let child = gtk::FlowBoxChild::builder()
            .child(&clamp)
            .focusable(false)
            .build();
        Tile {
            child,
            thumbnail,
            logo,
            viewers,
            title,
            channel,
            count,
            images: RefCell::default(),
        }
    }

    fn show(&self, item: &NetworkListingsItem) {
        let snippet = item.snippet.clone().unwrap_or_default();
        let title = match snippet.title.as_str() {
            "" => "Untitled",
            title => title,
        };
        for (label, text) in [(&self.title, title), (&self.channel, &snippet.channel_name)] {
            label.set_label(text);
            label.set_tooltip_text(Some(text));
        }
        let noun = match (snippet.live, snippet.user_count) {
            (true, 1) => "viewer",
            (true, _) => "viewers",
            (false, 1) => "view",
            (false, _) => "views",
        };
        self.viewers
            .set_label(&format!("{} {noun}", format_count(snippet.user_count)));
        self.viewers.set_visible(snippet.user_count > 0);
        self.count.set_label(&format_count(item.user_count.into()));
        self.count
            .set_tooltip_text(Some("Watching from this network"));
        self.count.set_visible(item.user_count > 0);
        let images = [snippet.thumbnail, snippet.channel_logo];
        if self.images.borrow().as_ref() != Some(&images) {
            let [thumbnail, logo] = &images;
            self.thumbnail
                .set_paintable(images::thumbnail(thumbnail.as_ref()).as_ref());
            let logo = images::snippet(logo.as_ref()).or_else(super::monkey);
            self.logo.set_paintable(logo.as_ref());
            self.images.replace(Some(images));
        }
    }
}
