// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile, its devices, and how this one looks.

use adw::prelude::*;
use data_encoding::BASE64;
use gtk::glib;
use prost::Message;
use strims_proto::profile::v1::profile_frontend_methods::{DeleteDevice, ListDevices};
use strims_proto::profile::v1::{DeleteDeviceRequest, Device, ListDevicesRequest};
use strims_proto::replication::v1::CreatePairingTokenRequest;
use strims_proto::replication::v1::replication_frontend_methods::CreatePairingToken;

use super::form::{Choice, List, Nav, Page, date, delete, link, switch};
use crate::prefs::Scheme;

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
    let pair = adw::ActionRow::builder()
        .title("Copy pairing token")
        .subtitle("Logs another device in to this profile. Treat it like the password.")
        .activatable(true)
        .build();
    pair.add_suffix(&gtk::Image::from_icon_name("edit-copy-symbolic"));
    let ctx = nav.ctx.clone();
    pair.connect_activated(move |row| {
        let (ctx, row) = (ctx.clone(), row.clone());
        glib::spawn_future_local(async move {
            let res = ctx
                .call_or_toast::<CreatePairingToken>(
                    CreatePairingTokenRequest::default(),
                    "Couldn't make a token",
                )
                .await;
            if let Some(token) = res.and_then(|r| r.token) {
                row.clipboard()
                    .set_text(&BASE64.encode(&token.encode_to_vec()));
                ctx.toast("Token copied to the clipboard");
            }
        });
    });
    page.group("", &[&devices, &pair]);
    page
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
