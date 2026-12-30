// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The settings.

use super::*;

pub const STORIES: &[Story] = &[
    story("Settings/Profile", WINDOW, |w, p| {
        settings(w, p, "profile", &[])
    }),
    story("Settings/Devices", WINDOW, |w, p| {
        settings(w, p, "profile", &["Devices"])
    }),
    story("Settings/Appearance", WINDOW, |w, p| {
        settings(w, p, "appearance", &[])
    }),
    story("Settings/Networks", WINDOW, |w, p| {
        settings(w, p, "networks", &[])
    }),
    story("Settings/Network Create", WINDOW, |w, p| {
        settings(w, p, "network-create", &[])
    }),
    story("Settings/Network Join", WINDOW, |w, p| {
        settings(w, p, "network-join", &[])
    }),
    story("Settings/Network", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network"])
    }),
    story("Settings/Network Peers", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Peers"])
    }),
    story("Settings/Network Directory", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Directory"])
    }),
    story("Settings/Network Invite", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Create Invite"])
    }),
    story("Settings/Bootstraps", WINDOW, |w, p| {
        settings(w, p, "bootstraps", &[])
    }),
    story("Settings/Chat Servers", WINDOW, |w, p| {
        settings(w, p, "chat", &[])
    }),
    story("Settings/Chat Server", WINDOW, |w, p| {
        settings(w, p, "chat", &["test"])
    }),
    story("Settings/Emotes", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes"])
    }),
    story("Settings/Emote", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes", "NODDERS"])
    }),
    story("Settings/Video", WINDOW, |w, p| {
        settings(w, p, "video", &[])
    }),
    story("Settings/Channels", WINDOW, |w, p| {
        settings(w, p, "video", &["Channels"])
    }),
    story("Settings/Channel", WINDOW, |w, p| {
        settings(w, p, "video", &["Channels", "Create Channel"])
    }),
    story("Settings/Autoseed", WINDOW, |w, p| {
        settings(w, p, "autoseed", &[])
    }),
    story("Settings/Connections", WINDOW, |w, p| {
        settings(w, p, "vnic", &[])
    }),
    story("Settings/Debug", WINDOW, |w, p| {
        settings(w, p, "debug", &[])
    }),
];
