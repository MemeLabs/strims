// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The network rail, notifications and invites.

use strims_proto::network::v1::network_event::{Body, NetworkPeerCountUpdate};

use super::*;
use crate::ui::{add_network, invite};

const NARROW: (i32, i32) = (360, 600);

pub const STORIES: &[Story] = &[
    story("Rail/Names", WINDOW, |w, prefs| {
        prefs.update(|p| p.wide_nav = true);
        rail(w, prefs)
    }),
    story("Rail/Gems", WINDOW, rail),
    story("Notifications/Stack", WINDOW, notified),
    story("Notifications/Narrow", NARROW, notified),
    story("Add Network/Form", WINDOW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        Box::new(move || add_network::show(&ctx))
    }),
    story("Add Network/Narrow", NARROW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        Box::new(move || add_network::show(&ctx))
    }),
    story("Add Network/Refused", WINDOW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Broken);
        let root = w.clone();
        Box::new(move || {
            add_network::show(&ctx);
            press(&root, "Create");
        })
    }),
    story("Invite/Code", WINDOW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        let root = w.clone();
        Box::new(move || {
            invite::show(&ctx, "");
            press(&root, "Continue");
        })
    }),
    story("Invite/Preview", WINDOW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        Box::new(move || invite::show(&ctx, &fixtures::invite_code(9, "Night Market")))
    }),
    story("Invite/Narrow", NARROW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        Box::new(move || invite::show(&ctx, &fixtures::invite_code(9, "Night Market")))
    }),
    story("Invite/Loading", WINDOW, |w, prefs| {
        let ctx = Ctx::new(
            fixtures::api_over(|method, _| {
                (method == "strims.network.v1.NetworkFrontend.List").then_some(Reply::Pending)
            }),
            "slug".into(),
            fixtures::OWN_KEY.to_vec(),
            prefs.clone(),
            w,
        );
        Box::new(move || invite::show(&ctx, &fixtures::invite_code(9, "Night Market")))
    }),
    story("Invite/Unreadable", WINDOW, |w, prefs| {
        let (ctx, _) = shell(w, prefs, World::Full);
        Box::new(move || invite::show(&ctx, "https://strims.gg/invite/abc123"))
    }),
];

fn notified(w: &adw::ToastOverlay, prefs: &Store<Prefs>) -> After {
    let ctx = Ctx::new(
        fixtures::notifying(),
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        prefs.clone(),
        w,
    );
    let shell = Shell::new(&ctx);
    w.set_child(Some(shell.widget()));
    keep(w, shell);
    nothing()
}

fn rail(w: &adw::ToastOverlay, prefs: &Store<Prefs>) -> After {
    let (ctx, _) = shell(w, prefs, World::Full);
    Box::new(move || {
        for (network_id, peer_count) in [(2, 0), (3, 500), (4, 1200), (6, 0)] {
            let update = NetworkPeerCountUpdate {
                network_id,
                peer_count,
            };
            ctx.networks
                .update(|n| n.apply(Body::NetworkPeerCountUpdate(update)));
        }
    })
}

/// Clicks the dialog's button of this label.
fn press(root: &adw::ToastOverlay, label: &str) {
    let button = root.root().and_then(|w| {
        find::<gtk::Button>(&w, &|b| {
            b.label().as_deref() == Some(label) && b.has_css_class("pill")
        })
    });
    if let Some(button) = button {
        button.emit_clicked();
    }
}
