// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The player.

use strims_proto::network::v1::directory::{Listing, listing};

use super::*;
use crate::ui::player::site::stand_in;

/// Stands in for a site's player.
const SITE: &str = "<!doctype html><title>Site</title>
<body style='margin:0;height:100vh;display:grid;place-items:center;background:#241b3a;color:#fff;font:bold 40px Cantarell'>
A site's own player";

fn playing(root: &adw::ToastOverlay, prefs: &Store<Prefs>, item: usize) -> Shell {
    let (ctx, s) = shell(root, prefs, World::Full);
    watch(&ctx, item);
    s
}

pub const STORIES: &[Story] = &[
    story("Layout/Playing", WINDOW, |w, p| {
        let s = playing(w, p, 0);
        let after = room(&s);
        Box::new(move || {
            after();
            s.player().show_controls();
        })
    }),
    story("Layout/Embed", WINDOW, |w, p| {
        stand_in(SITE);
        room(&playing(w, p, 9))
    }),
    story("Player/Site Failed", WINDOW, |w, p| {
        stand_in("");
        room(&playing(w, p, 9))
    }),
    story("Player/Quality", WINDOW, |w, p| {
        let s = playing(w, p, 0);
        let root = w.clone();
        Box::new(move || {
            s.player().show_controls();
            let menu =
                find::<gtk::MenuButton>(&root, &|m| m.tooltip_text().as_deref() == Some("Quality"));
            if let Some(menu) = menu {
                menu.popup();
            }
        })
    }),
    story("Player/Muted", WINDOW, |w, p| {
        p.update(|p| p.muted = true);
        let s = playing(w, p, 0);
        Box::new(move || s.player().show_controls())
    }),
    story("Player/Full Height", WINDOW, |w, p| {
        let _shell = playing(w, p, 0);
        press(w, "Fill the page with the player")
    }),
    story("Player/Unplayable", WINDOW, |w, p| {
        let (ctx, _) = shell(w, p, World::Full);
        ctx.go(Go::Watch {
            network_key: fixtures::network_key(1),
            listing: Listing {
                content: Some(listing::Content::Media(listing::Media {
                    mime_type: "video/webm".into(),
                    swarm_uri: "magnet:?xt=urn:ppspp:1".into(),
                })),
            },
        });
        nothing()
    }),
    story("Player/Picture-in-picture", WINDOW, |w, p| {
        let _shell = playing(w, p, 0);
        press(w, "Picture-in-picture")
    }),
    story("Player/Mini", WINDOW, |w, p| {
        let (ctx, s) = shell(w, p, World::Full);
        watch(&ctx, 0);
        ctx.go(Go::Directory(None));
        s.player().set_mini(true);
        Box::new(move || s.player().show_controls())
    }),
];

/// Clicks the button of this tooltip.
fn press(root: &adw::ToastOverlay, label: &'static str) -> After {
    let root = root.clone();
    Box::new(move || {
        let button = find::<gtk::Button>(&root, &|b| b.tooltip_text().as_deref() == Some(label));
        if let Some(button) = button {
            button.emit_clicked();
        }
    })
}
