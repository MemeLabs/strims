// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile, its devices, and how this one looks.

use adw::prelude::*;
use data_encoding::BASE64;
use gtk::{gdk, glib};
use prost::Message;
use strims_proto::profile::v1::profile_frontend_methods::{DeleteDevice, ListDevices};
use strims_proto::profile::v1::{DeleteDeviceRequest, Device, ListDevicesRequest};
use strims_proto::replication::v1::CreatePairingTokenRequest;
use strims_proto::replication::v1::replication_frontend_methods::CreatePairingToken;

use qrcodegen::{QrCode, QrCodeEcc};

use super::fields::{Choice, link, switch};
use super::form::{List, Nav, Page, date, delete};
use crate::api::ApiError;
use crate::prefs::Scheme;
use crate::ui::{Ctx, clear};

pub fn profile(nav: &Nav) -> Page {
    let page = Page::new("Profile");
    let name = adw::ActionRow::builder()
        .title("Name")
        .subtitle(glib::markup_escape_text(&nav.ctx.name))
        .css_classes(["property"])
        .build();
    let key = adw::ActionRow::builder()
        .title("Public key")
        .subtitle(data_encoding::BASE64URL_NOPAD.encode(&nav.ctx.key))
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build();
    page.group("", &[&name, &key]);
    let devices = link("Devices", {
        let nav = nav.clone();
        move || nav.push(&devices(&nav))
    });
    let pair = link("Pairing Token", {
        let nav = nav.clone();
        move || nav.push(&pairing(&nav))
    });
    pair.set_subtitle("Logs another device in to this profile");
    page.group("", &[&devices, &pair]);
    page
}

/// The side of a QR code's module, in pixels.
const MODULE: usize = 4;
/// The blank around a QR code, in modules.
const QUIET: usize = 4;

/// A QR code's grey pixels, and how many a side has.
fn qr_pixels(text: &str) -> Option<(Vec<u8>, usize)> {
    let code = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
    let modules = usize::try_from(code.size()).ok()? + 2 * QUIET;
    let side = modules * MODULE;
    let at = |pixel: usize| {
        i32::try_from(pixel / MODULE).unwrap_or(i32::MAX) - i32::try_from(QUIET).unwrap_or(0)
    };
    let pixels = (0..side * side)
        .map(|i| {
            if code.get_module(at(i % side), at(i / side)) {
                0
            } else {
                0xff
            }
        })
        .collect();
    Some((pixels, side))
}

fn qr_texture(text: &str) -> Option<gdk::Texture> {
    let (pixels, side) = qr_pixels(text)?;
    let size = i32::try_from(side).ok()?;
    let texture = gdk::MemoryTexture::new(
        size,
        size,
        gdk::MemoryFormat::G8,
        &glib::Bytes::from_owned(pixels),
        side,
    );
    Some(texture.upcast())
}

fn pairing(nav: &Nav) -> Page {
    let page = Page::new("Pairing Token");
    let about = gtk::Label::builder()
        .label(
            "Scan this on another device, or paste the token there, to log it in to \
             this profile. Whoever has it can do the same: treat it like the password.",
        )
        .wrap(true)
        .xalign(0.0)
        .build();
    page.add(&about);
    let shown = page.section();
    let ctx = nav.ctx.clone();
    page.on_show(move |_| {
        let (ctx, shown) = (ctx.clone(), shown.clone());
        async move {
            let token = ctx
                .api
                .call::<CreatePairingToken>(CreatePairingTokenRequest::default())
                .await?
                .token
                .ok_or_else(|| ApiError::new("the node made no token"))?;
            show_token(&ctx, &shown, &BASE64.encode(&token.encode_to_vec()));
            Ok(())
        }
    });
    page
}

fn show_token(ctx: &Ctx, shown: &gtk::Box, token: &str) {
    clear(shown);
    if let Some(texture) = qr_texture(token) {
        let picture = gtk::Picture::builder()
            .paintable(&texture)
            .alternative_text("The token's QR code")
            .content_fit(gtk::ContentFit::ScaleDown)
            .halign(gtk::Align::Center)
            .css_classes(["settings-qr"])
            .build();
        shown.append(&picture);
    } else {
        let note = gtk::Label::builder()
            .label("The token is too long for a QR code. Copy it instead.")
            .wrap(true)
            .xalign(0.0)
            .css_classes(["muted"])
            .build();
        shown.append(&note);
    }
    let text = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .accepts_tab(false)
        .wrap_mode(gtk::WrapMode::Char)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .css_classes(["settings-text"])
        .build();
    text.update_property(&[gtk::accessible::Property::Label("Pairing token")]);
    text.buffer().set_text(token);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&text)
        .min_content_height(60)
        .max_content_height(240)
        .propagate_natural_height(true)
        .css_classes(["card"])
        .build();
    shown.append(&scroll);
    let copy = gtk::Button::builder()
        .label("Copy Token")
        .halign(gtk::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    let (ctx, token) = (ctx.clone(), token.to_owned());
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&token);
        ctx.toast("Token copied to the clipboard");
    });
    shown.append(&copy);
    shown.set_visible(true);
}

fn devices(nav: &Nav) -> Page {
    let page = Page::new("Devices");
    let current = List::new(&page, "This Device", "Unknown");
    let others = List::new(&page, "Other Devices", "No other devices");
    let title = |d: &Device| match d.device.as_str() {
        "" => format!("Device {}", d.id),
        name => name.to_owned(),
    };
    let row = move |d: &Device| {
        let seen = match d.last_login {
            0 => d.os.clone(),
            at => format!("{} · last login {}", d.os, date(at)),
        };
        adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title(d)))
            .subtitle(glib::markup_escape_text(seen.trim_start_matches(" · ")))
            .build()
    };
    page.on_show({
        let ctx = nav.ctx.clone();
        move |reload| {
            let ctx = ctx.clone();
            let (current, others) = (current.clone(), others.clone());
            async move {
                let res = ctx.api.call::<ListDevices>(ListDevicesRequest {}).await?;
                current.set(res.current_device.iter().map(row).collect());
                let own = res.current_device.map(|d| d.id);
                let rows = res
                    .devices
                    .iter()
                    .filter(|d| Some(d.id) != own)
                    .map(|d| {
                        let row = row(d);
                        let req = DeleteDeviceRequest { id: d.id };
                        delete::<DeleteDevice>(&row, &ctx, "this device", &reload, req);
                        row
                    })
                    .collect();
                others.set(rows);
                Ok(())
            }
        }
    });
    page
}

pub fn appearance(nav: &Nav) -> Page {
    let page = Page::new("Appearance");
    let prefs = nav.ctx.prefs.get().clone();
    let scheme = Choice::new("Color scheme");
    scheme.set(vec![
        ("Follow System".into(), Scheme::System),
        ("Light".into(), Scheme::Light),
        ("Dark".into(), Scheme::Dark),
    ]);
    scheme.select(&prefs.scheme);
    let ctx = nav.ctx.clone();
    scheme.on_change(move |s| ctx.set_prefs(|p| p.scheme = s));
    let left = switch("Chat on the left");
    left.set_active(prefs.chat_left);
    let ctx = nav.ctx.clone();
    left.connect_active_notify(move |row| {
        let on = row.is_active();
        ctx.set_prefs(|p| p.chat_left = on);
    });
    page.group("", &[&scheme, &left]);
    page
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_qr_code_has_its_corners_inside_a_blank_edge() {
        let (pixels, side) = qr_pixels("token").unwrap();
        // Version 1 has 21 modules a side.
        assert_eq!(side, (21 + 2 * QUIET) * MODULE);
        let at = |x: usize, y: usize| pixels[(y * side + x) * MODULE];
        assert_eq!(at(QUIET - 1, QUIET), 0xff);
        for (x, y) in [(0, 0), (20, 0), (0, 20)] {
            assert_eq!(at(x + QUIET, y + QUIET), 0);
        }
    }

    #[test]
    fn a_token_too_long_for_a_code_has_none() {
        assert!(qr_pixels(&"a".repeat(2_900)).is_some());
        assert!(qr_pixels(&"a".repeat(3_000)).is_none());
    }
}
