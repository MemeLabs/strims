// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What moves by itself in the views, and holding it still for a picture.

use std::cell::Cell;

use adw::prelude::*;
use gtk::glib;

thread_local! {
    static HELD: Cell<Option<i64>> = const { Cell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Says whether pictures on the screen are still being drawn.
pub fn set_busy(busy: bool) {
    BUSY.set(busy);
}

/// Whether pictures on the screen are still being drawn.
pub fn is_busy() -> bool {
    BUSY.get()
}

/// Holds the views built from here on still, at a time in Unix seconds.
pub fn hold(now: i64) {
    HELD.set(Some(now));
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
        settings.set_gtk_cursor_blink(false);
    }
}

/// The time in Unix seconds.
pub fn now() -> i64 {
    HELD.get()
        .unwrap_or_else(|| glib::DateTime::now_utc().map_or(0, |t| t.to_unix()))
}

/// A centered spinner. It turns whether or not the desktop has animations
/// on, as something is loading either way.
pub fn spinner() -> gtk::Widget {
    const SIZE: i32 = 48;
    let spinner: gtk::Widget = if HELD.get().is_some() {
        // A spinner's paintable turns only while its widget is mapped.
        let unmapped = gtk::Label::new(None);
        let paintable = adw::SpinnerPaintable::new(Some(&unmapped));
        let image = gtk::Image::from_paintable(Some(&paintable));
        image.set_pixel_size(SIZE);
        image.upcast()
    } else {
        adw::Spinner::new().upcast()
    };
    spinner.set_size_request(SIZE, SIZE);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner
}
