// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What moves by itself in the views, and holding it still for a picture.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::chat::v1::ui_config::AnimateEmotes;

thread_local! {
    static HELD: Cell<Option<i64>> = const { Cell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static ELSEWHERE: Cell<bool> = const { Cell::new(false) };
    static CHOSEN: (Option<gio::Settings>, Option<gio::Settings>) = (
        settings("org.gnome.desktop.interface", "enable-animations"),
        settings("org.gnome.desktop.a11y.interface", "reduced-motion"),
    );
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

/// Whether emotes move, by the chat setting. GNOME reports animations off to
/// apps on a desktop drawn without a GPU, whatever its user chose, so their
/// own choice counts as the system's.
pub fn is_moving(setting: AnimateEmotes) -> bool {
    HELD.get().is_none()
        && match setting {
            AnimateEmotes::System => chosen().unwrap_or_else(reported),
            AnimateEmotes::Always => true,
            AnimateEmotes::Never => false,
        }
}

/// Calls `f` when what the system prefers may have changed, until `widget`
/// is destroyed.
pub fn watch(widget: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let f = Rc::new(f);
    let mut watched: Vec<(glib::Object, glib::SignalHandlerId)> = Vec::new();
    CHOSEN.with(|(on, reduced)| {
        for settings in [on, reduced].into_iter().flatten() {
            let f = f.clone();
            let id = settings.connect_changed(None, move |_, _| f());
            watched.push((settings.clone().upcast(), id));
        }
    });
    if let Some(settings) = gtk::Settings::default() {
        let id = settings.connect_gtk_enable_animations_notify(move |_| f());
        watched.push((settings.upcast(), id));
    }
    let watched = Cell::new(watched);
    widget.connect_destroy(move |_| {
        for (settings, id) in watched.take() {
            settings.disconnect(id);
        }
    });
}

fn reported() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// Whether a desktop, by its `XDG_CURRENT_DESKTOP`, is GNOME, or doesn't say.
fn is_gnome(desktop: Option<&str>) -> bool {
    desktop.is_none_or(|d| d.is_empty() || d.split(':').any(|d| d.eq_ignore_ascii_case("gnome")))
}

/// Says what the desktop is, by its `XDG_CURRENT_DESKTOP`. It's taken for
/// GNOME until then.
pub fn set_desktop(desktop: Option<&str>) {
    ELSEWHERE.set(!is_gnome(desktop));
}

/// What the user chose in GNOME's settings, if that's their desktop. Others
/// may have its settings installed, and not go by them.
fn chosen() -> Option<bool> {
    if ELSEWHERE.get() {
        return None;
    }
    CHOSEN.with(|(on, reduced)| {
        let on = on.as_ref()?.boolean("enable-animations");
        let reduced = reduced.as_ref().map(|s| s.string("reduced-motion"));
        Some(on && reduced.is_none_or(|r| r != "reduce"))
    })
}

/// GNOME's settings of a schema that has a key.
fn settings(schema: &str, key: &str) -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup(schema, true).filter(|s| s.has_key(key))?;
    Some(gio::Settings::new(schema))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gnomes_settings_are_the_desktops() {
        assert!([None, Some(""), Some("GNOME"), Some("ubuntu:GNOME")].map(is_gnome) == [true; 4]);
        assert!([Some("KDE"), Some("XFCE"), Some("X-Cinnamon")].map(is_gnome) == [false; 3]);
    }
}
