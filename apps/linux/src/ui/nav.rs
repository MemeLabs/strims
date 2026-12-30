// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The rail of the user's networks.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_proto::network::v1::UpdateDisplayOrderRequest;
use strims_proto::network::v1::network_frontend_methods::UpdateDisplayOrder;

use super::{Ctx, Go, clear, icon_button, images};
use crate::store::Store;

/// The rail; `current` is the key of the network whose directory shows.
pub fn build(ctx: &Ctx, current: &Store<Option<Vec<u8>>>) -> gtk::Widget {
    let items = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let expand = icon_button("sidebar-show-symbolic", "Show network names");
    expand.connect_clicked({
        let ctx = ctx.clone();
        move |_| ctx.set_prefs(|p| p.wide_nav = !p.wide_nav)
    });
    let all = icon_button("view-grid-symbolic", "All networks");
    all.connect_clicked({
        let ctx = ctx.clone();
        move |_| ctx.go(Go::Directory(None))
    });
    let menu = gtk::gio::Menu::new();
    menu.append(Some("Create Network"), Some("win.settings::network-create"));
    menu.append(Some("Join with Invite"), Some("win.settings::network-join"));
    let add = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a network")
        .menu_model(&menu)
        .direction(gtk::ArrowType::Right)
        .css_classes(["flat"])
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.append(&expand);
    content.append(&all);
    content.append(&items);
    content.append(&add);
    let root = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::External)
        .css_classes(["network-nav"])
        .build();

    let draw: Rc<dyn Fn()> = Rc::new({
        let (ctx, current) = (ctx.clone(), current.clone());
        let root = root.downgrade();
        move || {
            if let Some(root) = root.upgrade() {
                let wide = ctx.prefs.get().wide_nav;
                root.set_width_request(if wide { 200 } else { 60 });
                draw(&ctx, &items, wide, current.get().as_deref());
                let current = current.get();
                let class = current.is_none().then_some("current");
                all.set_css_classes(&["flat", class.unwrap_or("flat")]);
            }
        }
    });
    ctx.networks.watch(&root, {
        let draw = draw.clone();
        move |_| draw()
    });
    current.watch(&root, {
        let draw = draw.clone();
        move |_| draw()
    });
    let wide = std::cell::Cell::new(ctx.prefs.get().wide_nav);
    ctx.prefs.watch(&root, move |p| {
        if wide.replace(p.wide_nav) != p.wide_nav {
            draw();
        }
    });
    root.upcast()
}

fn draw(ctx: &Ctx, items: &gtk::Box, wide: bool, current: Option<&[u8]>) {
    clear(items);
    let networks = ctx.networks.get();
    for n in networks.ordered() {
        let id = n.network.id;
        let gem: gtk::Widget = match networks.icons.get(&id).and_then(images::image) {
            Some(icon) => gtk::Image::builder()
                .paintable(&icon)
                .pixel_size(40)
                .overflow(gtk::Overflow::Hidden)
                .css_classes(["gem"])
                .build()
                .upcast(),
            None => gtk::Label::builder()
                .label(n.name.chars().take(1).collect::<String>().to_uppercase())
                .css_classes(["gem", "letter"])
                .build()
                .upcast(),
        };
        let overlay = gtk::Overlay::builder().child(&gem).build();
        overlay.add_overlay(
            &gtk::Label::builder()
                .label(n.peer_count.to_string())
                .css_classes(["badge"])
                .halign(gtk::Align::End)
                .valign(gtk::Align::End)
                .build(),
        );
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&overlay);
        if wide {
            row.append(&super::line(&n.name, &[]));
        }
        let tip = format!("{} ({} peers)", n.name, n.peer_count);
        let button = gtk::Button::builder()
            .child(&row)
            .tooltip_text(&tip)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&tip)]);
        if Some(n.key.as_slice()) == current {
            button.add_css_class("current");
        }
        button.connect_clicked({
            let (ctx, key) = (ctx.clone(), n.key.clone());
            move |_| ctx.go(Go::Directory(Some(key.clone())))
        });
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .content(&gdk::ContentProvider::for_value(&id.to_value()))
            .build();
        drag.connect_drag_begin(|source, _| {
            if let Some(w) = source.widget() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 20, 20);
            }
        });
        button.add_controller(drag);
        let drop = gtk::DropTarget::new(glib::Type::U64, gdk::DragAction::MOVE);
        drop.connect_drop({
            let ctx = ctx.clone();
            move |_, value, _, _| {
                let Ok(from) = value.get::<u64>() else {
                    return false;
                };
                let order = ctx.networks.get().moved(from, id);
                let ctx = ctx.clone();
                // It redraws the row this drop is on.
                glib::idle_add_local_once(move || {
                    ctx.networks.update(|n| n.set_order(order.clone()));
                    ctx.send::<UpdateDisplayOrder>(
                        UpdateDisplayOrderRequest { network_ids: order },
                        "Couldn't save the order",
                    );
                });
                true
            }
        });
        button.add_controller(drop);
        items.append(&button);
    }
}
