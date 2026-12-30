// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The header's search: what is on over every network, and other sites'
//! streams by their URLs.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_proto::network::v1::directory::directory_frontend_methods::GetListings;
use strims_proto::network::v1::directory::listing::embed::Service;
use strims_proto::network::v1::directory::{
    FrontendGetListingsRequest, Listing, ListingContentType, listing,
};

use super::directory::Filter;
use super::{Ctx, Go, images, line};
use crate::listings::{Listings, matches};
use crate::share;
use crate::store::Store;

const MAX_RESULTS: usize = 10;
const MIN_WIDTH: i32 = 360;
const MAX_HEIGHT: i32 = 540;
const LOGO_SIZE: i32 = 32;

const ANGELTHUMP: &[u8] = include_bytes!("../../../../assets/directory/angelthump.png");
const TWITCH: &[u8] = include_bytes!("../../../../assets/directory/twitch.png");
const YOUTUBE: &[u8] = include_bytes!("../../../../assets/directory/youtube.png");

/// The search. Clones share it.
#[derive(Clone)]
pub struct Search(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    filter: Store<Filter>,
    entry: gtk::SearchEntry,
    popover: gtk::Popover,
    scroll: gtk::ScrolledWindow,
    view: gtk::Viewport,
    list: gtk::ListBox,
    /// The user is in the entry.
    active: Cell<bool>,
    /// What was on when they came to it.
    listings: RefCell<Listings>,
    /// The logos of those that have shown, by network and listing.
    logos: RefCell<BTreeMap<(u64, u64), Option<gdk::Texture>>>,
    /// The logo of those without one.
    monkey: OnceCell<Option<gdk::Texture>>,
    task: RefCell<Option<glib::JoinHandle<()>>>,
    results: RefCell<Vec<Found>>,
}

/// A result: a stream on a network.
#[derive(Clone)]
struct Found {
    network_key: Vec<u8>,
    listing: Listing,
    /// What its row says.
    name: String,
}

impl Search {
    pub fn new(ctx: &Ctx, filter: &Store<Filter>) -> Search {
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Search…")
            .width_request(200)
            .hexpand(true)
            .build();
        entry.update_property(&[
            gtk::accessible::Property::Label("Search streams"),
            gtk::accessible::Property::HasPopup(true),
        ]);
        let list = gtk::ListBox::builder()
            .accessible_role(gtk::AccessibleRole::ListBox)
            .selection_mode(gtk::SelectionMode::Single)
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Search results")]);
        let view = gtk::Viewport::builder().child(&list).build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(MAX_HEIGHT)
            .build();
        // It never takes the focus from the entry.
        let popover = gtk::Popover::builder()
            .child(&scroll)
            .autohide(false)
            .can_focus(false)
            .has_arrow(false)
            .css_classes(["search-results"])
            .build();
        popover.set_parent(&entry);
        entry.connect_destroy({
            let popover = popover.clone();
            move |_| popover.unparent()
        });
        let search = Search(Rc::new(Inner {
            ctx: ctx.clone(),
            filter: filter.clone(),
            entry,
            popover,
            scroll,
            view,
            list,
            active: Cell::new(false),
            listings: RefCell::default(),
            logos: RefCell::default(),
            monkey: OnceCell::new(),
            task: RefCell::default(),
            results: RefCell::default(),
        }));
        search.connect();
        search
    }

    pub fn widget(&self) -> &gtk::SearchEntry {
        &self.0.entry
    }

    pub fn focus(&self) {
        self.0.entry.grab_focus();
    }

    fn connect(&self) {
        let weak = Rc::downgrade(&self.0);
        let with = move |f: &dyn Fn(&Search)| {
            if let Some(inner) = weak.upgrade() {
                f(&Search(inner));
            }
        };
        let entry = &self.0.entry;
        entry.connect_changed({
            let with = with.clone();
            move |_| with(&|s| s.show())
        });
        entry.connect_activate({
            let with = with.clone();
            move |_| {
                with(&|s| {
                    let at = s.0.list.selected_row().map_or(0, |r| r.index());
                    s.open(at);
                });
            }
        });
        entry.connect_stop_search({
            let with = with.clone();
            move |_| with(&|s| s.leave())
        });
        self.0.list.connect_row_activated({
            let with = with.clone();
            move |_, row| with(&|s| s.open(row.index()))
        });
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter({
            let with = with.clone();
            move |_| {
                with(&|s| {
                    s.enter();
                    s.show();
                });
            }
        });
        focus.connect_leave({
            let with = with.clone();
            move |_| with(&|s| s.close())
        });
        entry.add_controller(focus);
        // An input method has the keys first.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&self.0);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(inner) => Search(inner).key(key, state),
            None => glib::Propagation::Proceed,
        });
        entry.add_controller(keys);

        let click = gtk::GestureClick::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .button(0)
            .build();
        click.connect_pressed(move |click, _, x, y| {
            let Some(root) = click.widget() else { return };
            // The results are on a surface of their own.
            let surface = click.last_event(None).and_then(|e| e.surface());
            let here = root.native().and_then(|n| n.surface()) == surface;
            with(&|s| {
                let entry = s.0.entry.upcast_ref::<gtk::Widget>();
                let at = root.pick(x, y, gtk::PickFlags::DEFAULT);
                let on_entry = at.is_some_and(|w| w == *entry || w.is_ancestor(entry));
                if here && !on_entry {
                    s.leave();
                }
            });
        });
        // Only while the results show.
        self.0.popover.connect_map({
            let click = click.clone();
            move |p| {
                if let Some(root) = p.parent().and_then(|e| e.root()) {
                    root.add_controller(click.clone());
                }
            }
        });
        self.0.popover.connect_unmap(move |_| {
            if let Some(root) = click.widget() {
                root.remove_controller(&click);
            }
        });
    }

    /// Asks what is on, as the user comes to the entry.
    fn enter(&self) {
        if self.0.active.replace(true) {
            return;
        }
        let (ctx, weak) = (self.0.ctx.clone(), Rc::downgrade(&self.0));
        let task = glib::spawn_future_local(async move {
            let req = FrontendGetListingsRequest {
                content_types: vec![
                    ListingContentType::Media.into(),
                    ListingContentType::Embed.into(),
                ],
                ..Default::default()
            };
            let res = ctx.call_or_toast::<GetListings>(req, "Can't search");
            let (Some(res), Some(inner)) = (res.await, weak.upgrade()) else {
                return;
            };
            let mut listings = Listings::default();
            for l in res.listings {
                listings.add(l);
            }
            inner.listings.replace(listings);
            inner.logos.take();
            Search(inner).refresh();
        });
        self.0.task.replace(Some(task));
    }

    /// Shows the results again, keeping the selected one.
    fn refresh(&self) {
        let inner = &self.0;
        let at = |i: i32| usize::try_from(i).ok();
        let selected = inner.list.selected_row().and_then(|r| at(r.index()));
        let selected = selected.and_then(|i| inner.results.borrow().get(i).cloned());
        self.show();
        let Some(selected) = selected else { return };
        let same =
            |f: &Found| (&f.network_key, &f.listing) == (&selected.network_key, &selected.listing);
        let to = inner.results.borrow().iter().position(same);
        let row = to
            .and_then(|i| i32::try_from(i).ok())
            .and_then(|i| inner.list.row_at_index(i));
        inner.list.select_row(row.as_ref());
    }

    /// Hides the results, as the user has left the entry.
    fn close(&self) {
        self.0.active.set(false);
        if let Some(task) = self.0.task.take() {
            task.abort();
        }
        self.0.popover.popdown();
    }

    fn leave(&self) {
        self.close();
        if let Some(root) = self.0.entry.root() {
            root.set_focus(None::<&gtk::Widget>);
        }
    }

    fn key(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let count = i32::try_from(self.0.results.borrow().len()).unwrap_or(0);
        let chord = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK;
        if count == 0 || !self.0.popover.is_visible() || state.intersects(chord) {
            return glib::Propagation::Proceed;
        }
        let at = self.0.list.selected_row().map(|r| r.index());
        let to = match key {
            gdk::Key::Down | gdk::Key::KP_Down | gdk::Key::Tab => at.map_or(0, |i| i + 1) % count,
            gdk::Key::Up | gdk::Key::KP_Up | gdk::Key::ISO_Left_Tab => {
                (at.unwrap_or(0) + count - 1) % count
            }
            _ => return glib::Propagation::Proceed,
        };
        if let Some(row) = self.0.list.row_at_index(to) {
            self.0.list.select_row(Some(&row));
            self.0.view.scroll_to(&row, None);
            let at = usize::try_from(to).unwrap_or(0);
            let name = self.0.results.borrow().get(at).map(|f| f.name.clone());
            self.announce(&name.unwrap_or_default());
        }
        glib::Propagation::Stop
    }

    /// Has a screen reader say what the entry's focus doesn't.
    fn announce(&self, message: &str) {
        self.0
            .entry
            .announce(message, gtk::AccessibleAnnouncementPriority::Medium);
    }

    /// Shows the results for the query, while the user is in the entry.
    fn show(&self) {
        let inner = &self.0;
        let query = inner.entry.text();
        let mut results = Vec::new();
        let mut rows = Vec::new();
        if let Some(embed) = share::embed(&query) {
            let kind = share::kind(&embed);
            let logo = service_logo(embed.service());
            let listing = Listing {
                content: Some(listing::Content::Embed(embed)),
            };
            let first = inner.filter.get().network.clone();
            let networks = inner.ctx.networks.get();
            let mut networks = networks.ordered();
            networks.sort_by_key(|n| first.as_ref() != Some(&n.key));
            for n in networks {
                let lines = [format!("Add {kind}"), format!("to {}", n.name)];
                let name = lines.join(" ");
                rows.push(row(logo.as_ref(), &[], &lines, &name));
                results.push(Found {
                    network_key: n.key.clone(),
                    listing: listing.clone(),
                    name,
                });
            }
        } else {
            let listings = inner.listings.borrow();
            let mut logos = inner.logos.borrow_mut();
            let found = listings
                .watchable()
                .into_iter()
                .filter(|(_, i)| matches(i, &query));
            for (network, item) in found.take(MAX_RESULTS) {
                let Some(s) = &item.snippet else { continue };
                let logo = logos
                    .entry((network.id, item.id))
                    .or_insert_with(|| images::snippet(s.channel_logo.as_ref()))
                    .as_ref()
                    .or_else(|| inner.monkey.get_or_init(super::monkey).as_ref());
                let lines: Vec<String> = [s.title.trim(), s.channel_name.trim(), &network.name]
                    .into_iter()
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect();
                let name = lines.join(", ");
                rows.push(row(logo, &["logo"], &lines, &name));
                results.push(Found {
                    network_key: network.key.clone(),
                    listing: item.listing.clone().unwrap_or_default(),
                    name,
                });
            }
        }
        let count = results.len();
        let changed = inner.results.replace(results).len() != count;
        if count == 0 {
            return inner.popover.popdown();
        }
        super::clear_list(&inner.list);
        for row in rows {
            inner.list.append(&row);
        }
        if !inner.active.get() {
            return;
        }
        // A list that scrolls has a least height, of more than a row.
        inner.scroll.set_vscrollbar_policy(if count > MAX_RESULTS {
            gtk::PolicyType::Automatic
        } else {
            gtk::PolicyType::Never
        });
        let width = inner.entry.width().max(MIN_WIDTH);
        inner.popover.set_width_request(width);
        if changed || !inner.popover.is_visible() {
            self.announce(&match count {
                1 => "1 result".to_owned(),
                n => format!("{n} results"),
            });
        }
        // The popover is placed by the entry's size.
        if inner.entry.width() > 0 {
            return inner.popover.popup();
        }
        let weak = Rc::downgrade(inner);
        glib::idle_add_local_once(move || {
            if let Some(i) = weak.upgrade()
                && i.active.get()
                && !i.results.borrow().is_empty()
            {
                i.popover.popup();
            }
        });
    }

    fn open(&self, index: i32) {
        let found = usize::try_from(index)
            .ok()
            .and_then(|i| self.0.results.borrow().get(i).cloned());
        let Some(found) = found else { return };
        self.0.entry.set_text("");
        self.leave();
        self.0.ctx.go(Go::Watch {
            network_key: found.network_key,
            listing: found.listing,
        });
    }
}

/// A result's row: the first line over the rest.
fn row(
    logo: Option<&gdk::Texture>,
    classes: &[&str],
    lines: &[String],
    name: &str,
) -> gtk::ListBoxRow {
    let image = gtk::Image::builder()
        .pixel_size(LOGO_SIZE)
        .css_classes(classes.to_vec())
        .overflow(gtk::Overflow::Hidden)
        .build();
    image.set_paintable(logo);
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    if let Some((first, rest)) = lines.split_first() {
        text.append(&line(first, &["heading"]));
        if !rest.is_empty() {
            // The line runs from left to right with each isolated, so that
            // one written from right to left doesn't change their order.
            let rest: Vec<String> = rest
                .iter()
                .map(|l| format!("\u{2068}{l}\u{2069}"))
                .collect();
            let rest = format!("\u{200e}{}", rest.join(" · "));
            text.append(&line(&rest, &["muted"]));
        }
    }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&image);
    content.append(&text);
    let row = gtk::ListBoxRow::builder()
        .accessible_role(gtk::AccessibleRole::Option)
        .child(&content)
        .focusable(false)
        .build();
    row.update_property(&[gtk::accessible::Property::Label(name)]);
    row
}

fn service_logo(service: Service) -> Option<gdk::Texture> {
    images::texture(match service {
        Service::DirectoryListingEmbedServiceAngelthump => ANGELTHUMP,
        Service::DirectoryListingEmbedServiceTwitchStream
        | Service::DirectoryListingEmbedServiceTwitchVod => TWITCH,
        Service::DirectoryListingEmbedServiceYoutube => YOUTUBE,
        Service::DirectoryListingEmbedServiceUndefined => return None,
    })
}
