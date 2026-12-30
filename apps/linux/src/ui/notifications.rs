// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's notifications: a stack of cards over the window, and the
//! desktop's while a dialog covers them or the window isn't the one in
//! use.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::notification::v1::notification::Status;
use strims_proto::notification::v1::notification_frontend_methods::{Dismiss, Watch};
use strims_proto::notification::v1::{DismissRequest, Notification, WatchRequest, event};

use super::{Ctx, spawn_for};
use crate::networks::one_line;

/// How long after it was raised a notification shows.
const SHOWN_MS: i64 = 5_000;
/// How long the watch is quiet once it sent what the node held already.
const QUIET_US: i64 = 3_000_000;
/// How far apart the clocks of the node and this device may be.
const SKEW_MS: i64 = 60_000;
/// How often a card under a dialog looks whether it has closed.
const COVERED: Duration = Duration::from_millis(500);
/// The app's action that a click on the desktop's notification runs.
const PRESENT: &str = "show-window";

struct Card {
    widget: gtk::Widget,
    expiry: glib::SourceId,
    /// A dialog has covered it since it came.
    covered: bool,
}

struct Cards {
    ctx: Ctx,
    list: gtk::Box,
    shown: RefCell<BTreeMap<u64, Card>>,
    /// When the watch last sent something, on the monotonic clock.
    heard: Cell<i64>,
    /// The watch has sent what the node held.
    live: Cell<bool>,
}

/// Shows the notifications that come until `root` is destroyed, over what
/// it holds.
pub fn watch(ctx: &Ctx, root: &adw::BreakpointBin) {
    let mut events = ctx.api.stream::<Watch>(WatchRequest {});
    let hear = shown_over(ctx, root);
    spawn_for(root, async move {
        while let Some(Ok(e)) = events.next().await {
            if let Some(body) = e.event.and_then(|e| e.body) {
                hear(body);
            }
        }
    });
}

/// What shows a watch's events over what `root` holds, while it is kept.
pub fn shown_over(ctx: &Ctx, root: &adw::BreakpointBin) -> impl Fn(event::Body) + use<> {
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .css_classes(["notifications"])
        .build();
    let content = root.child();
    root.set_child(gtk::Widget::NONE);
    let overlay = gtk::Overlay::new();
    overlay.set_child(content.as_ref());
    overlay.add_overlay(&list);
    root.set_child(Some(&overlay));

    let cards = Rc::new(Cards {
        ctx: ctx.clone(),
        list,
        shown: RefCell::default(),
        heard: Cell::new(glib::monotonic_time()),
        live: Cell::default(),
    });
    move |body| {
        cards.heard();
        match body {
            event::Body::Notification(n) => cards.show(&n),
            event::Body::Dismiss(id) => cards.dismissed(id),
        }
    }
}

/// How much longer a notification raised at `created_at` shows, both in Unix
/// ms; none if its time has passed. The clock that dated it may be ahead or
/// behind; a `new` one, raised while the watch runs, shows in full.
fn left(created_at: i64, now: i64, new: bool) -> Option<Duration> {
    let age = now.saturating_sub(created_at);
    let age = if new && age < SKEW_MS { 0 } else { age };
    let left = SHOWN_MS.saturating_sub(age);
    u64::try_from(left.min(SHOWN_MS))
        .ok()
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
}

fn look(status: Status) -> (&'static str, &'static str, &'static str) {
    match status {
        Status::Info => ("info", "dialog-information-symbolic", "Notice"),
        Status::Success => ("success", "object-select-symbolic", "Success"),
        Status::Warning => ("warning", "dialog-warning-symbolic", "Warning"),
        Status::Error => ("error", "dialog-error-symbolic", "Error"),
    }
}

/// The title, or the message of one without.
fn heading(n: &Notification) -> (String, Option<String>) {
    let (title, message) = (one_line(&n.title), one_line(&n.message));
    if title.is_empty() {
        (message, None)
    } else {
        (title, Some(message).filter(|m| !m.is_empty()))
    }
}

impl Cards {
    fn heard(&self) {
        let now = glib::monotonic_time();
        if now - self.heard.replace(now) > QUIET_US {
            self.live.set(true);
        }
    }

    fn show(self: &Rc<Self>, n: &Notification) {
        self.hide(n.id);
        let now = glib::real_time() / 1000;
        let Some(left) = left(n.created_at, now, self.live.get()) else {
            return;
        };
        let widget = self.card(n);
        self.list.append(&widget);
        let (_, _, kind) = look(n.status());
        let (title, message) = heading(n);
        let said = format!(
            "{kind}: {title}. {}",
            message.as_deref().unwrap_or_default()
        );
        self.list
            .announce(&said, gtk::AccessibleAnnouncementPriority::Medium);
        let card = Card {
            widget,
            expiry: self.expire_in(n.id, left),
            covered: self.covered(),
        };
        self.shown.borrow_mut().insert(n.id, card);
        self.tell_desktop(n);
    }

    fn expire_in(self: &Rc<Self>, id: u64, after: Duration) -> glib::SourceId {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(after, move || {
            if let Some(cards) = weak.upgrade() {
                cards.expire(id);
            }
        })
    }

    /// Takes the card away, or gives one that came under a dialog its time
    /// once the dialog closes.
    fn expire(self: &Rc<Self>, id: u64) {
        let card = self.shown.borrow_mut().remove(&id);
        let Some(mut card) = card else { return };
        if !card.covered {
            self.list.remove(&card.widget);
            return;
        }
        card.covered = self.covered();
        card.expiry = self.expire_in(
            id,
            if card.covered {
                COVERED
            } else {
                Duration::from_millis(SHOWN_MS.unsigned_abs())
            },
        );
        self.shown.borrow_mut().insert(id, card);
    }

    /// Whether a dialog is over the cards.
    fn covered(&self) -> bool {
        self.window()
            .and_downcast::<adw::ApplicationWindow>()
            .is_some_and(|w| w.visible_dialog().is_some())
    }

    /// The node no longer holds it.
    fn dismissed(&self, id: u64) {
        self.hide(id);
        if let Some(app) = self.window().and_then(|w| w.application()) {
            app.withdraw_notification(&desktop_id(id));
        }
    }

    fn hide(&self, id: u64) {
        let card = self.shown.borrow_mut().remove(&id);
        if let Some(card) = card {
            card.expiry.remove();
            self.list.remove(&card.widget);
        }
    }

    /// A click dismisses it on the node, which then takes it back from here
    /// and from the profile's other devices.
    fn card(&self, n: &Notification) -> gtk::Widget {
        let (class, icon, kind) = look(n.status());
        let (title, message) = heading(n);
        let label = |text: &str, class: &str, lines| {
            gtk::Label::builder()
                .label(text)
                .css_classes([class])
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .natural_wrap_mode(gtk::NaturalWrapMode::None)
                .max_width_chars(30)
                .lines(lines)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build()
        };
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text.append(&label(&title, "heading", 3));
        if let Some(message) = &message {
            text.append(&label(message, "message", 8));
        }
        let row = gtk::Box::builder().spacing(10).build();
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(&text);
        row.append(
            &gtk::Image::builder()
                .icon_name("window-close-symbolic")
                .valign(gtk::Align::Start)
                .css_classes(["dimmed"])
                .build(),
        );
        let card = gtk::Button::builder()
            .child(&row)
            .width_request(300)
            .tooltip_text("Dismiss")
            .css_classes(["notification", class])
            .build();
        let said = format!(
            "{kind}: {title}. {}",
            message.as_deref().unwrap_or_default()
        );
        card.update_property(&[gtk::accessible::Property::Label(&said)]);
        let (ctx, id) = (self.ctx.clone(), n.id);
        card.connect_clicked(move |_| {
            ctx.send::<Dismiss>(DismissRequest { ids: vec![id] }, "Couldn't dismiss it");
        });
        card.upcast()
    }

    fn window(&self) -> Option<gtk::Window> {
        self.list.root().and_downcast()
    }

    fn tell_desktop(&self, n: &Notification) {
        let covered = self.covered();
        let Some(window) = self.window().filter(|w| covered || !w.is_active()) else {
            return;
        };
        let Some(app) = window.application() else {
            return;
        };
        let present = gio::SimpleAction::new(PRESENT, None);
        let window = window.downgrade();
        present.connect_activate(move |_, _| {
            if let Some(window) = window.upgrade() {
                window.present();
            }
        });
        app.add_action(&present);
        let (title, message) = heading(n);
        let desktop = gio::Notification::new(&title);
        if message.is_some() {
            desktop.set_body(message.as_deref());
        }
        desktop.set_default_action(&format!("app.{PRESENT}"));
        if n.status() == Status::Error {
            desktop.set_priority(gio::NotificationPriority::High);
        }
        app.send_notification(Some(&desktop_id(n.id)), &desktop);
    }
}

fn desktop_id(id: u64) -> String {
    format!("notification-{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_shows_for_its_first_five_seconds() {
        let ms = |ms| Some(Duration::from_millis(ms));
        assert_eq!(left(10_000, 10_000, false), ms(5_000));
        assert_eq!(left(10_000, 13_000, false), ms(2_000));
        assert_eq!(left(10_000, 15_000, false), None);
        for new in [false, true] {
            assert_eq!(left(0, i64::MAX, new), None);
            assert_eq!(left(i64::MAX, 0, new), ms(5_000));
            assert_eq!(left(i64::MIN, i64::MAX, new), None);
        }
    }

    #[test]
    fn a_new_notification_shows_though_the_nodes_clock_is_behind() {
        let whole = Some(Duration::from_millis(5_000));
        assert_eq!(left(10_000, 13_000, true), whole);
        assert_eq!(left(10_000, 40_000, true), whole);
        assert_eq!(left(10_000, 100_000, true), None);
    }

    #[test]
    fn a_notifications_text_keeps_to_its_lines() {
        let note = |title: &str, message: &str| {
            heading(&Notification {
                title: title.into(),
                message: message.into(),
                ..Default::default()
            })
        };
        assert_eq!(note("a\n\nb", "c\nd"), ("a b".into(), Some("c d".into())));
        assert_eq!(note("a", " \n"), ("a".into(), None));
        assert_eq!(note("", "c"), ("c".into(), None));
    }
}
