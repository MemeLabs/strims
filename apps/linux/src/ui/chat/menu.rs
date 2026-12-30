// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the chat pane shows between threads: rooms, whispers and the chat
//! settings.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use strims_proto::chat::v1::DeleteWhisperThreadRequest;
use strims_proto::chat::v1::chat_frontend_methods::DeleteWhisperThread;
use strims_proto::network::v1::directory::directory_frontend_methods::{GetUsers, WatchListings};
use strims_proto::network::v1::directory::{
    FrontendGetUsersRequest, FrontendWatchListingsRequest, ListingContentType,
};

use super::{Panel, prefs};
use crate::listings::Listings;
use crate::store::Store;
use crate::ui::{self, Ctx};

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
        .margin_top(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&switcher);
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

fn whispers(ctx: &Ctx, panel: &Panel) -> gtk::Widget {
    let (stack, groups) = page(
        "system-users-symbolic",
        "No Whispers",
        "People on your networks show here to whisper to",
    );
    let threads = adw::PreferencesGroup::builder().title("Recent").build();
    let users = adw::PreferencesGroup::builder().title("People").build();
    groups.append(&threads);
    groups.append(&users);
    let rows = Rc::new(std::cell::RefCell::new(Vec::<adw::ActionRow>::new()));
    let people = Rc::new(std::cell::RefCell::new(Vec::<adw::ActionRow>::new()));
    let show = Rc::new({
        let (stack, threads, users) = (stack.downgrade(), threads.clone(), users.clone());
        let (rows, people) = (rows.clone(), people.clone());
        move || {
            let (t, u) = (rows.borrow().len(), people.borrow().len());
            threads.set_visible(t > 0);
            users.set_visible(u > 0);
            if let Some(stack) = stack.upgrade() {
                stack.set_visible_child_name(if t + u == 0 { "empty" } else { "groups" });
            }
        }
    });

    let weak = Rc::downgrade(&panel.0);
    let delete = ctx.clone();
    panel.whispers().watch(&stack, {
        let (threads, show, weak) = (threads.clone(), show.clone(), weak.clone());
        move |all| {
            for row in rows.take() {
                threads.remove(&row);
            }
            let mut sorted: Vec<_> = all.values().collect();
            sorted.sort_by_key(|t| std::cmp::Reverse(t.last_message_time));
            for t in sorted {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&t.alias))
                    .activatable(true)
                    .build();
                if t.unread_count > 0 {
                    row.add_suffix(
                        &gtk::Label::builder()
                            .label(t.unread_count.to_string())
                            .css_classes(["badge"])
                            .valign(gtk::Align::Center)
                            .build(),
                    );
                }
                let remove = ui::icon_button("user-trash-symbolic", "Delete whispers");
                remove.set_valign(gtk::Align::Center);
                remove.connect_clicked({
                    let (ctx, peer_key, alias) =
                        (delete.clone(), t.peer_key.clone(), t.alias.clone());
                    move |b| {
                        let (ctx, peer_key) = (ctx.clone(), peer_key.clone());
                        let heading = format!("Delete whispers with {alias}?");
                        let b = b.clone();
                        glib::spawn_future_local(async move {
                            if ui::confirm(
                                &b,
                                &heading,
                                "They're deleted from all of your devices.",
                                "Delete",
                            )
                            .await
                            {
                                ctx.send::<DeleteWhisperThread>(
                                    DeleteWhisperThreadRequest { peer_key },
                                    "Couldn't delete the whispers",
                                );
                            }
                        });
                    }
                });
                row.add_suffix(&remove);
                let (weak, peer_key, alias) = (weak.clone(), t.peer_key.clone(), t.alias.clone());
                row.connect_activated(move |_| {
                    if let Some(p) = weak.upgrade() {
                        Panel(p).open_whispers(peer_key.clone(), &alias);
                    }
                });
                threads.add(&row);
                rows.borrow_mut().push(row);
            }
            show();
        }
    });

    // Who is on the networks, asked each time the page shows.
    let ctx = ctx.clone();
    stack.connect_map(move |_| {
        let (ctx, users, people) = (ctx.clone(), users.clone(), people.clone());
        let (show, weak) = (show.clone(), weak.clone());
        glib::spawn_future_local(async move {
            let Ok(res) = ctx.api.call::<GetUsers>(FrontendGetUsersRequest {}).await else {
                return;
            };
            for row in people.take() {
                users.remove(&row);
            }
            let mut found: Vec<(String, Vec<u8>)> = res
                .users
                .into_iter()
                .filter(|u| u.peer_key != ctx.key)
                .filter_map(|u| Some((u.aliases.into_iter().next()?.alias, u.peer_key)))
                .collect();
            found.sort_by_cached_key(|(alias, _)| alias.to_lowercase());
            for (alias, peer_key) in found {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&alias))
                    .activatable(true)
                    .build();
                let weak = weak.clone();
                row.connect_activated(move |_| {
                    if let Some(p) = weak.upgrade() {
                        Panel(p).open_whispers(peer_key.clone(), &alias);
                    }
                });
                users.add(&row);
                people.borrow_mut().push(row);
            }
            show();
        });
    });
    stack.upcast()
}
