// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The settings.

mod bulk;
mod chat;
mod fields;
mod form;
mod networks;
mod node;
mod profile;
mod scss;
mod style;
mod video;

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use self::form::{Nav, Page};
use super::Ctx;

type Build = fn(&Nav) -> Page;

/// The sidebar's sections.
const SECTIONS: &[(&str, &str, &str, Build)] = &[
    (
        "profile",
        "Profile",
        "avatar-default-symbolic",
        profile::profile,
    ),
    (
        "appearance",
        "Appearance",
        "applications-graphics-symbolic",
        profile::appearance,
    ),
    (
        "networks",
        "Networks",
        "network-workgroup-symbolic",
        networks::list,
    ),
    (
        "bootstraps",
        "Bootstraps",
        "network-server-symbolic",
        node::bootstraps,
    ),
    (
        "chat",
        "Chat Servers",
        "user-available-symbolic",
        chat::servers,
    ),
    ("video", "Video", "camera-video-symbolic", video::video),
    (
        "autoseed",
        "Autoseed",
        "folder-publicshare-symbolic",
        node::autoseed,
    ),
    (
        "vnic",
        "Connections",
        "network-transmit-receive-symbolic",
        node::vnic,
    ),
    ("debug", "Debug", "utilities-terminal-symbolic", node::debug),
];

/// The settings' dialog on `page`: a section, or one of the forms the
/// network menus open.
pub fn build(ctx: &Ctx, page: &str) -> adw::Dialog {
    let (section, form): (&str, Option<Build>) = match page {
        "network-create" => ("networks", Some(networks::create)),
        "network-join" => ("networks", Some(networks::join)),
        page => (page, None),
    };
    let list = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
    for (_, title, icon, _) in SECTIONS {
        let row = gtk::Box::builder()
            .spacing(12)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(&gtk::Label::new(Some(title)));
        list.append(&row);
    }
    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let sidebar = adw::ToolbarView::builder().content(&sidebar_scroll).build();
    sidebar.add_top_bar(&adw::HeaderBar::new());
    let split = adw::NavigationSplitView::builder()
        .sidebar(
            &adw::NavigationPage::builder()
                .title("Settings")
                .child(&sidebar)
                .build(),
        )
        .min_sidebar_width(190.0)
        .max_sidebar_width(220.0)
        .show_content(true)
        .build();

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&split));
    // Toasts show over the dialog, not under it.
    let ctx = ctx.with_toasts(&toasts);
    let open: Rc<dyn Fn(usize, Option<Build>)> = Rc::new({
        let split = split.downgrade();
        move |at, form| {
            let (Some(split), Some((_, title, _, build))) = (split.upgrade(), SECTIONS.get(at))
            else {
                return;
            };
            let view = adw::NavigationView::new();
            let nav = Nav {
                ctx: ctx.clone(),
                view: view.downgrade(),
            };
            let page = build(&nav);
            page.page.set_tag(Some("root"));
            nav.push(&page);
            if let Some(form) = form {
                nav.push(&form(&nav));
            }
            split.set_content(Some(
                &adw::NavigationPage::builder()
                    .title(*title)
                    .child(&view)
                    .build(),
            ));
        }
    });
    let at = SECTIONS
        .iter()
        .position(|(name, ..)| *name == section)
        .unwrap_or(0);
    let row = i32::try_from(at).ok().and_then(|at| list.row_at_index(at));
    list.select_row(row.as_ref());
    open(at, form);
    list.connect_row_activated({
        let split = split.downgrade();
        move |_, row| {
            if let Ok(at) = usize::try_from(row.index()) {
                open(at, None);
            }
            if let Some(split) = split.upgrade() {
                split.set_show_content(true);
            }
        }
    });

    let dialog = adw::Dialog::builder()
        .title("Settings")
        .child(&toasts)
        .content_width(860)
        .content_height(640)
        .width_request(340)
        .height_request(300)
        .build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        560.0,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    dialog.add_breakpoint(narrow);
    // Its pages hold the navigation, and the navigation them.
    dialog.connect_closed(move |_| {
        // It says nothing more as it goes.
        toasts.set_sensitive(false);
        let split = split.clone();
        glib::idle_add_local_once(move || split.set_content(None::<&adw::NavigationPage>));
    });
    dialog
}
