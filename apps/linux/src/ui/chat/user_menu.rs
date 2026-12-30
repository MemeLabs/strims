// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The menu of a peer named in the messages: the stream they watch, their
//! tag, and what to do with them.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};
use strims_proto::chat::v1::message::DirectoryRef;
use strims_proto::network::v1::directory::directory_frontend_methods::GetListing;
use strims_proto::network::v1::directory::{
    FrontendGetListingRequest, FrontendGetListingResponse, ListingQuery, ListingSnippet,
    listing_query,
};

use super::popup;
use super::view::{Action, Who};
use crate::listings::format_count;
use crate::ui::{self, Ctx, images};

/// The colors a peer is tagged with.
const TAG_COLORS: [&str; 6] = ["red", "orange", "green", "purple", "blue", "yellow"];

/// Opens the menu at a point of `at`, held by `parent`.
pub fn open(
    ctx: &Ctx,
    parent: &gtk::Box,
    at: &impl IsA<gtk::Widget>,
    point: (f64, f64),
    who: &Who,
    viewed: Option<DirectoryRef>,
    act: Rc<dyn Fn(Action)>,
) {
    let settings = ctx.chat.get();
    let highlighted = settings.highlights.contains_key(&who.peer_key);
    let ignored = settings.ignores.contains_key(&who.peer_key);
    let tag = settings.tags.get(&who.peer_key).map(|t| t.color.clone());
    drop(settings);

    let group = gio::SimpleActionGroup::new();
    let add = |section: &gio::Menu, id: &str, label: &str, action: Action| {
        let entry = gio::SimpleAction::new(id, None);
        let act = act.clone();
        entry.connect_activate(move |_, _| act(action.clone()));
        group.add_action(&entry);
        section.append(Some(label), Some(&format!("peer.{id}")));
    };
    let custom = |section: &gio::Menu, id: &str| {
        let item = gio::MenuItem::new(None, None);
        item.set_attribute_value("custom", Some(&id.to_variant()));
        section.append_item(&item);
    };
    let first = gio::Menu::new();
    custom(&first, "stream");
    custom(&first, "tag");
    let label = if highlighted {
        "Unhighlight"
    } else {
        "Highlight"
    };
    let action = Action::Highlight(who.clone(), !highlighted);
    add(&first, "highlight", label, action);
    let label = if ignored { "Unignore" } else { "Ignore" };
    let action = Action::Ignore(who.clone(), !ignored);
    add(&first, "ignore", label, action);
    let talk = gio::Menu::new();
    add(&talk, "whisper", "Whisper", Action::Whisper(who.clone()));
    let action = Action::Mention(who.nick.clone());
    add(&talk, "mention", "Mention", action);
    let action = Action::Copy(who.nick.clone());
    add(&talk, "copy", "Copy Name", action);
    let menu = gio::Menu::new();
    menu.append_section(Some(&who.nick), &first);
    menu.append_section(None, &talk);

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("peer", Some(&group));
    let act = Rc::new({
        let popover = popover.downgrade();
        move |action| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            act(action);
        }
    });
    // Hidden until the stream is known to be on.
    let stream = gtk::Button::builder()
        .css_classes(["flat", "stream-card"])
        .visible(false)
        .build();
    let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
    place.append(&stream);
    popover.add_child(&place, "stream");
    if let Some(viewed) = viewed {
        show_stream(ctx, &stream, viewed, act.clone());
    }
    popover.add_child(&tags(who, tag.as_deref(), &act), "tag");
    popup(&popover, parent, at, Some(point));
}

fn tags(who: &Who, current: Option<&str>, act: &Rc<impl Fn(Action) + 'static>) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(4)
        .css_classes(["tags"])
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    row.update_property(&[gtk::accessible::Property::Label("Tag")]);
    row.append(
        &gtk::Label::builder()
            .label("Tag")
            .hexpand(true)
            .xalign(0.0)
            .build(),
    );
    let clear = ui::icon_button("edit-clear-symbolic", "Clear the tag");
    clear.set_sensitive(current.is_some());
    clear.connect_clicked({
        let (who, act) = (who.clone(), act.clone());
        move |_| act(Action::Tag(who.clone(), None))
    });
    row.append(&clear);
    for color in TAG_COLORS {
        let label = if current == Some(color) {
            format!("Tagged {color}")
        } else {
            format!("Tag {color}")
        };
        let swatch = gtk::Button::builder()
            .css_classes(["swatch", color])
            .tooltip_text(&label)
            .valign(gtk::Align::Center)
            .build();
        swatch.update_property(&[gtk::accessible::Property::Label(&label)]);
        if current == Some(color) {
            swatch.add_css_class("current");
        }
        let (who, act) = (who.clone(), act.clone());
        swatch.connect_clicked(move |_| act(Action::Tag(who.clone(), Some(color.to_owned()))));
        row.append(&swatch);
    }
    row
}

/// Fills the card with the stream, if it is still listed.
fn show_stream(
    ctx: &Ctx,
    card: &gtk::Button,
    viewed: DirectoryRef,
    act: Rc<impl Fn(Action) + 'static>,
) {
    let (ctx, weak) = (ctx.clone(), card.downgrade());
    glib::spawn_future_local(async move {
        let req = FrontendGetListingRequest {
            query: Some(ListingQuery {
                query: Some(listing_query::Query::Id(viewed.directory_id)),
            }),
            network_key: viewed.network_key.clone(),
        };
        let Ok(res) = ctx.api.call::<GetListing>(req).await else {
            return;
        };
        let FrontendGetListingResponse {
            listing,
            snippet: Some(snippet),
            user_count,
            ..
        } = res
        else {
            return;
        };
        let viewed = DirectoryRef {
            listing: viewed.listing.or(listing),
            ..viewed
        };
        let Some(card) = weak.upgrade().filter(|_| viewed.listing.is_some()) else {
            return;
        };
        draw_stream(&card, &snippet, user_count);
        card.connect_clicked(move |_| act(Action::Watch(viewed.clone())));
        card.set_visible(true);
    });
}

fn draw_stream(card: &gtk::Button, snippet: &ListingSnippet, user_count: u32) {
    let viewers = format_count(user_count.into());
    let thumbnail = gtk::Picture::builder()
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["thumbnail"])
        .build();
    thumbnail.set_paintable(images::thumbnail(snippet.thumbnail.as_ref()).as_ref());
    let picture = gtk::Overlay::builder()
        .child(
            &adw::Clamp::builder()
                .maximum_size(112)
                .tightening_threshold(112)
                .child(&thumbnail)
                .build(),
        )
        .valign(gtk::Align::Center)
        .build();
    let count = gtk::Label::builder()
        .label(&viewers)
        .css_classes(["osd", "viewers"])
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .build();
    picture.add_overlay(&count);
    let channel = gtk::Box::builder().spacing(6).build();
    let logo = gtk::Image::builder()
        .pixel_size(20)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["logo"])
        .build();
    let picture_of = images::snippet(snippet.channel_logo.as_ref()).or_else(ui::monkey);
    logo.set_paintable(picture_of.as_ref());
    channel.append(&logo);
    let name = ui::line(&snippet.channel_name, &[]);
    name.set_max_width_chars(18);
    channel.append(&name);
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    text.append(&channel);
    let title = ui::line(&snippet.title, &["muted"]);
    title.set_max_width_chars(18);
    text.append(&title);
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&picture);
    row.append(&text);
    card.set_child(Some(&row));
    let label = format!(
        "Watch {}: {}, {viewers} watching",
        snippet.channel_name, snippet.title
    );
    card.update_property(&[gtk::accessible::Property::Label(&label)]);
}
