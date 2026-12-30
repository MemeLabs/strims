// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the chat pane shows between threads: rooms, whispers and the chat
//! settings.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use strims_proto::chat::v1::chat_frontend_methods::DeleteWhisperThread;
use strims_proto::chat::v1::{DeleteWhisperThreadRequest, WhisperThread};
use strims_proto::network::v1::directory::directory_frontend_methods::{GetUsers, WatchListings};
use strims_proto::network::v1::directory::{
    FrontendGetUsersRequest, FrontendGetUsersResponse, FrontendWatchListingsRequest,
    ListingContentType,
};

use super::{Panel, Topic, badge, on_context_menu, popup_menu, prefs};
use crate::chat::peer_networks;
use crate::listings::Listings;
use crate::store::Store;
use crate::ui::{self, Ctx, still};

pub fn build(ctx: &Ctx, panel: &Panel) -> gtk::Widget {
    let stack = adw::ViewStack::new();
    stack.add_titled_with_icon(
        &rooms(ctx, panel),
        Some("rooms"),
        "Rooms",
        "user-available-symbolic",
    );
    stack.add_titled_with_icon(
        &whispers(ctx, panel),
        Some("whispers"),
        "Whispers",
        "system-users-symbolic",
    );
    stack.add_titled_with_icon(
        &prefs::build(ctx),
        Some("settings"),
        "Settings",
        "emblem-system-symbolic",
    );
    let switcher = adw::ViewSwitcher::builder()
        .stack(&stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .hexpand(true)
        .build();
    let close = ui::icon_button("window-close-symbolic", "Close the menu");
    close.set_valign(gtk::Align::Center);
    let weak = panel.downgrade();
    close.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            Panel(p).close_menu();
        }
    });
    let header = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    header.append(&switcher);
    header.append(&close);
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["room-menu"])
        .build();
    root.append(&header);
    stack.set_vexpand(true);
    root.append(&stack);
    root.upcast()
}

/// A scrolling column of groups, and a page for when there are none.
fn page(icon: &str, title: &str, description: &str) -> (gtk::Stack, gtk::Box) {
    let groups = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&groups)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .css_classes(["compact"])
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scroll, Some("groups"));
    (stack, groups)
}

fn rooms(ctx: &Ctx, panel: &Panel) -> gtk::Widget {
    let (stack, groups) = page(
        "user-available-symbolic",
        "No Rooms",
        "Chat rooms of your networks show here",
    );
    let listings = Store::<Listings>::default();
    let api = ctx.api.clone();
    ui::spawn_for(&stack, {
        let listings = listings.clone();
        async move {
            let mut events = api.stream::<WatchListings>(FrontendWatchListingsRequest {
                content_types: vec![ListingContentType::Chat.into()],
                ..Default::default()
            });
            while let Some(Ok(e)) = events.next().await {
                listings.update(|l| l.apply(e.events));
            }
        }
    });
    let panel = Rc::downgrade(&panel.0);
    let owner = stack.clone();
    let stack_ref = stack.downgrade();
    listings.watch(&owner, move |l| {
        let Some(stack) = stack_ref.upgrade() else {
            return;
        };
        ui::clear(&groups);
        let rooms = l.rooms();
        for (network, rooms) in &rooms {
            let group = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(&network.name))
                .build();
            for room in rooms {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&room.name))
                    .activatable(true)
                    .build();
                row.add_suffix(
                    &gtk::Label::builder()
                        .label(match room.user_count {
                            1 => "1 user".to_owned(),
                            n => format!("{n} users"),
                        })
                        .css_classes(["muted"])
                        .build(),
                );
                let (panel, network_key, room) = (panel.clone(), network.key.clone(), room.clone());
                row.connect_activated(move |_| {
                    if let Some(p) = panel.upgrade() {
                        Panel(p).open_room(network_key.clone(), room.key.clone(), &room.name);
                    }
                });
                group.add(&row);
            }
            groups.append(&group);
        }
        stack.set_visible_child_name(if rooms.is_empty() { "empty" } else { "groups" });
    });
    stack.upcast()
}

/// What the whispers' page shows.
struct Whispers {
    /// Weak, as it holds this.
    stack: glib::WeakRef<gtk::Stack>,
    threads: adw::PreferencesGroup,
    people: adw::PreferencesGroup,
    rows: RefCell<Vec<(adw::PreferencesGroup, adw::ActionRow)>>,
    /// Who is on the networks.
    users: RefCell<FrontendGetUsersResponse>,
}

fn whispers(ctx: &Ctx, panel: &Panel) -> gtk::Widget {
    let (stack, groups) = page(
        "system-users-symbolic",
        "No Whispers",
        "People on your networks show here to whisper to",
    );
    let page = Rc::new(Whispers {
        stack: stack.downgrade(),
        threads: adw::PreferencesGroup::builder().title("Whispers").build(),
        people: adw::PreferencesGroup::builder().title("Chatters").build(),
        rows: RefCell::default(),
        users: RefCell::default(),
    });
    groups.append(&page.threads);
    groups.append(&page.people);

    let draw = Rc::new({
        let (page, panel, ctx) = (Rc::downgrade(&page), panel.downgrade(), ctx.clone());
        move || {
            if let (Some(page), Some(panel)) = (page.upgrade(), panel.upgrade()) {
                page.draw(&ctx, &Panel(panel));
            }
        }
    });
    panel.whispers().watch(&stack, {
        let draw = draw.clone();
        // The store is lent to its watchers.
        move |_| {
            let draw = draw.clone();
            glib::idle_add_local_once(move || draw());
        }
    });
    // Asked each time the page shows, and the page kept as long as it is.
    let ctx = ctx.clone();
    stack.connect_map(move |_| {
        let (ctx, draw, page) = (ctx.clone(), draw.clone(), page.clone());
        glib::spawn_future_local(async move {
            if let Ok(res) = ctx.api.call::<GetUsers>(FrontendGetUsersRequest {}).await {
                page.users.replace(res);
                draw();
            }
        });
    });
    stack.upcast()
}

impl Whispers {
    fn draw(&self, ctx: &Ctx, panel: &Panel) {
        for (group, row) in self.rows.take() {
            group.remove(&row);
        }
        let add = |group: &adw::PreferencesGroup, row: adw::ActionRow| {
            group.add(&row);
            self.rows.borrow_mut().push((group.clone(), row));
        };
        let users = self.users.borrow();
        let all = panel.whispers().get();
        let mut threads: Vec<_> = all.values().collect();
        threads.sort_by_key(|t| std::cmp::Reverse(t.last_message_time));
        for t in &threads {
            let online = users.users.iter().any(|u| u.peer_key == t.peer_key);
            add(&self.threads, self.thread_row(ctx, panel, t, online));
        }
        let mut people: Vec<(&str, &[u8])> = users
            .users
            .iter()
            .filter(|u| u.peer_key != ctx.key && !all.contains_key(&u.peer_key))
            .filter_map(|u| Some((u.aliases.first()?.alias.as_str(), u.peer_key.as_slice())))
            .collect();
        people.sort_by_cached_key(|(alias, _)| alias.to_lowercase());
        for (alias, peer_key) in &people {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(alias))
                .activatable(true)
                .build();
            let network = peer_networks(&users, peer_key).into_iter().next();
            let (weak, peer_key, alias) =
                (panel.downgrade(), peer_key.to_vec(), (*alias).to_owned());
            row.connect_activated(move |_| {
                if let Some(p) = weak.upgrade() {
                    let topic = Topic::Whisper(peer_key.clone());
                    Panel(p).open(topic, network.clone(), &alias);
                }
            });
            add(&self.people, row);
        }
        self.threads.set_visible(!threads.is_empty());
        self.people.set_visible(!people.is_empty());
        let empty = threads.is_empty() && people.is_empty();
        if let Some(stack) = self.stack.upgrade() {
            stack.set_visible_child_name(if empty { "empty" } else { "groups" });
        }
    }

    fn thread_row(
        &self,
        ctx: &Ctx,
        panel: &Panel,
        t: &WhisperThread,
        online: bool,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&t.alias))
            .activatable(true)
            .build();
        let state = if online { "Online" } else { "Offline" };
        let dot = gtk::Box::builder()
            .css_classes(["presence"])
            .valign(gtk::Align::Center)
            .tooltip_text(state)
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        dot.update_property(&[gtk::accessible::Property::Label(state)]);
        if online {
            dot.add_css_class("online");
        }
        row.add_prefix(&dot);
        if let Some(badge) = badge(t.unread_count) {
            badge.set_valign(gtk::Align::Center);
            row.add_suffix(&badge);
        }
        let at = glib::DateTime::from_unix_local(t.last_message_time / 1000);
        let now = glib::DateTime::from_unix_local(still::now());
        if let (Ok(at), Ok(now)) = (at, now) {
            row.add_suffix(
                &gtk::Label::builder()
                    .label(short_time(&at, &now))
                    .css_classes(["muted"])
                    .build(),
            );
        }
        let (weak, peer_key, alias) = (panel.downgrade(), t.peer_key.clone(), t.alias.clone());
        row.connect_activated(move |_| {
            if let Some(p) = weak.upgrade() {
                Panel(p).open_whispers(peer_key.clone(), &alias);
            }
        });
        let delete: Rc<dyn Fn()> = Rc::new({
            let (ctx, stack) = (ctx.clone(), self.stack.clone());
            let (peer_key, alias) = (t.peer_key.clone(), t.alias.clone());
            move || {
                if let Some(stack) = stack.upgrade() {
                    delete_thread(&ctx, &stack, peer_key.clone(), &alias);
                }
            }
        });
        // The rows are drawn again under an open menu: the pane holds it.
        on_context_menu(&row, {
            let (panel, delete) = (panel.downgrade(), delete.clone());
            move |row, at| {
                let delete = delete.clone();
                if let Some(panel) = panel.upgrade() {
                    let act = Box::new(move || delete());
                    popup_menu(&panel.root, row, at, vec![("Delete Whispers…", true, act)]);
                }
            }
        });
        let keys = gtk::ShortcutController::new();
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Delete"),
            Some(gtk::CallbackAction::new(move |_, _| {
                delete();
                glib::Propagation::Stop
            })),
        ));
        row.add_controller(keys);
        row
    }
}

fn delete_thread(ctx: &Ctx, parent: &gtk::Stack, peer_key: Vec<u8>, alias: &str) {
    let (ctx, parent) = (ctx.clone(), parent.clone());
    let heading = format!("Delete whispers with {alias}?");
    glib::spawn_future_local(async move {
        let body = "They're deleted from all of your devices.";
        if ui::confirm(&parent, &heading, body, "Delete").await {
            ctx.send::<DeleteWhisperThread>(
                DeleteWhisperThreadRequest { peer_key },
                "Couldn't delete the whispers",
            );
        }
    });
}

/// A time as short as `now` lets it be: the hour today, the day this year.
fn short_time(at: &glib::DateTime, now: &glib::DateTime) -> String {
    let format = if at.ymd() == now.ymd() {
        "%-l:%M %p"
    } else if at.year() == now.year() {
        "%b %d"
    } else {
        "%-m/%-d/%y"
    };
    at.format(format).map(String::from).unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn times_shorten() {
        let at = |s: &str| glib::DateTime::from_iso8601(s, None).unwrap();
        let now = at("2026-06-01T20:00:00Z");
        for (time, short) in [
            ("2026-06-01T09:05:00Z", "9:05 AM"),
            ("2026-06-01T15:30:00Z", "3:30 PM"),
            ("2026-05-01T20:00:00Z", "May 01"),
            ("2025-06-01T20:00:00Z", "6/1/25"),
        ] {
            assert_eq!(short_time(&at(time), &now), short);
        }
    }
}
