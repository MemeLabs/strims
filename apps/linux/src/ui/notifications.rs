// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's notifications, in the window or on the desktop.

use adw::prelude::*;
use gtk::gio;
use strims_proto::notification::v1::notification::Status;
use strims_proto::notification::v1::notification_frontend_methods::{Dismiss, Watch};
use strims_proto::notification::v1::{DismissRequest, Notification, WatchRequest, event};

use super::{Ctx, spawn_for};

/// Shows the notifications that come until `root` is destroyed.
pub fn watch(ctx: &Ctx, root: &adw::BreakpointBin) {
    let ctx = ctx.clone();
    let weak = root.downgrade();
    spawn_for(root, async move {
        let mut events = ctx.api.stream::<Watch>(WatchRequest {});
        while let Some(Ok(e)) = events.next().await {
            if let (Some(event::Body::Notification(n)), Some(root)) =
                (e.event.and_then(|e| e.body), weak.upgrade())
            {
                notify(&ctx, &root, n);
            }
        }
    });
}

/// Shows a notification in the window, or on the desktop when the window
/// isn't the one in use.
fn notify(ctx: &Ctx, root: &adw::BreakpointBin, n: Notification) {
    let text = match (n.title.as_str(), n.message.as_str()) {
        (title, "") => title.to_owned(),
        ("", message) => message.to_owned(),
        (title, message) => format!("{title}: {message}"),
    };
    let toast = adw::Toast::builder()
        .title(&text)
        .use_markup(false)
        .timeout(if n.status() == Status::Error { 0 } else { 6 })
        .build();
    toast.connect_dismissed({
        let (ctx, id) = (ctx.clone(), n.id);
        move |_| ctx.send::<Dismiss>(DismissRequest { ids: vec![id] }, "Couldn't dismiss it")
    });
    ctx.show_toast(toast);
    let window = root.root().and_downcast::<gtk::Window>();
    if let Some(app) = window
        .filter(|w| !w.is_active())
        .and_then(|w| w.application())
    {
        let desktop = gio::Notification::new("Strims");
        desktop.set_body(Some(&text));
        app.send_notification(Some(&format!("notification-{}", n.id)), &desktop);
    }
}
