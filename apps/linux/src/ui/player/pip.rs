// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The small window that floats over the others. An X11 window manager is
//! asked to keep it above; Wayland lets no program ask, so there it is the
//! user's to keep up, by the window menu a right click opens.

use adw::prelude::*;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};

use crate::media::soon;

const WIDTH: i32 = 426;
const HEIGHT: i32 = 240;

/// A window of `content` that can be dragged by any of it.
pub fn window(content: &impl IsA<gtk::Widget>) -> gtk::Window {
    let handle = gtk::WindowHandle::builder().child(content).build();
    let window = gtk::Window::builder()
        .title("Picture-in-Picture")
        .default_width(WIDTH)
        .default_height(HEIGHT)
        .child(&handle)
        .css_classes(["pip"])
        .build();
    // A title bar that takes no room leaves the window its edges to resize.
    let bar = gtk::Box::builder().visible(false).build();
    window.set_titlebar(Some(&bar));
    window.connect_map(|window| {
        let window = window.downgrade();
        soon(move || {
            if let Some(window) = window.upgrade()
                && let Err(e) = keep_above(&window)
            {
                tracing::debug!(error = %e, "couldn't keep the window above");
            }
        });
    });
    window
}

fn keep_above(window: &gtk::Window) -> Result<(), Box<dyn std::error::Error>> {
    let surface = window.surface().and_downcast::<gdk_x11::X11Surface>();
    let Some(surface) = surface else {
        return Ok(());
    };
    let id = u32::try_from(surface.xid())?;
    let display = WidgetExt::display(window).name();
    let (x11, screen) = x11rb::connect(Some(&display))?;
    let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(x11.intern_atom(false, name)?.reply()?.atom)
    };
    let root = x11rb::connection::Connection::setup(&x11)
        .roots
        .get(screen)
        .ok_or("no such screen")?
        .root;
    const ADD: u32 = 1;
    const APPLICATION: u32 = 1;
    let state = atom(b"_NET_WM_STATE")?;
    let data = [
        ADD,
        atom(b"_NET_WM_STATE_ABOVE")?,
        atom(b"_NET_WM_STATE_STICKY")?,
        APPLICATION,
        0,
    ];
    let event = ClientMessageEvent::new(32, id, state, data);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    x11.send_event(false, root, mask, event)?.check()?;
    Ok(())
}
