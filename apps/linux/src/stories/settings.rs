// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The settings.

use prost::Message as _;
use strims_proto::auth::v1::{PairingToken, ServerUserThing};
use strims_proto::autoseed::v1 as autoseed;
use strims_proto::chat::v1::emote_effect::{CustomCss, Effect};
use strims_proto::chat::v1::{self as chat, EmoteEffect, StyleSheet, style_sheet::Asset};
use strims_proto::debug::v1 as debug;
use strims_proto::network::v1 as network;
use strims_proto::replication::v1::CreatePairingTokenResponse;
use strims_proto::video::v1::video_channel::{Local, Owner, RemoteShare};
use strims_proto::video::v1::{self as video, VideoChannel};

use super::*;
use crate::api::Reply;

/// What a story does once the settings show.
enum Do {
    /// Opens the row of this title.
    Row(&'static str),
    /// Clicks the button of this label.
    Press(&'static str),
    /// Types over the entry whose title starts so.
    Type(&'static str, &'static str),
}

use Do::{Press, Row, Type};

pub const STORIES: &[Story] = &[
    story("Settings/Profile", WINDOW, |w, p| {
        settings(w, p, "profile", &[])
    }),
    story("Settings/Pairing Token", WINDOW, |w, p| {
        settings(w, p, "profile", &["Pairing Token"])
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
    story("Settings/Network Create Errors", WINDOW, |w, p| {
        let steps = &[Type("Your name", "no spaces"), Press("Create Network")];
        steps_in(w, p, World::Full, "network-create", steps)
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
    story("Settings/Network Reserved Names", WINDOW, |w, p| {
        settings(w, p, "networks", &["Test Network", "Reserved Names"])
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
    story("Settings/Chat Server Create", WINDOW, |w, p| {
        settings(w, p, "chat", &["Create Chat Server"])
    }),
    story("Settings/Emotes", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes"])
    }),
    story("Settings/Emotes Selected", WINDOW, |w, p| {
        let steps = &[Row("test"), Row("Emotes"), Press("Select all")];
        steps_in(w, p, World::Full, "chat", steps)
    }),
    story("Settings/Emote", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes", "NODDERS"])
    }),
    story("Settings/Emote Create Errors", WINDOW, |w, p| {
        let steps = &[
            Row("test"),
            Row("Emotes"),
            Row("Create Emote"),
            Row("Add Asset"),
            Press("Save"),
        ];
        steps_in(w, p, World::Full, "chat", steps)
    }),
    story("Settings/Emotes Create", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Emotes", "Create Several Emotes"])
    }),
    story("Settings/Modifier", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Modifiers", "spin"])
    }),
    story("Settings/Tag", WINDOW, |w, p| {
        settings(w, p, "chat", &["test", "Tags", "nsfw"])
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
    story("Settings/Channel Shared", WINDOW, |w, p| {
        settings(w, p, "video", &["Channels", "speedy_g"])
    }),
    story("Settings/Autoseed", WINDOW, |w, p| {
        settings(w, p, "autoseed", &[])
    }),
    story("Settings/Autoseed Rule Unlisted", WINDOW, |w, p| {
        settings(w, p, "autoseed", &["Old network"])
    }),
    story("Settings/Connections", WINDOW, |w, p| {
        settings(w, p, "vnic", &[])
    }),
    story("Settings/Connections Failed", WINDOW, |w, p| {
        steps_in(w, p, World::Broken, "vnic", &[])
    }),
    story("Settings/Debug", WINDOW, |w, p| {
        settings(w, p, "debug", &[])
    }),
];

/// Opens the settings, then takes `steps` in turn.
fn steps_in(
    root: &adw::ToastOverlay,
    prefs: &Store<Prefs>,
    world: World,
    page: &'static str,
    steps: &'static [Do],
) -> After {
    let (_, shell) = shell(root, prefs, world);
    // Its window may close before the last step.
    let root = root.downgrade();
    Box::new(move || {
        shell.open_settings(page);
        gtk::glib::spawn_future_local(async move {
            for step in steps {
                gtk::glib::timeout_future(std::time::Duration::from_millis(350)).await;
                let window = root.upgrade().and_then(|r| r.root());
                let dialog = window.and_then(|w| find::<adw::Dialog>(&w, &|_| true));
                let Some(dialog) = dialog else { return };
                take(&dialog, step);
            }
        });
    })
}

fn take(dialog: &adw::Dialog, step: &Do) {
    match step {
        Row(title) => {
            let row = find::<adw::ActionRow>(dialog, &|r| {
                r.title() == *title && r.is_activatable() && r.is_mapped()
            });
            if let Some(row) = row {
                adw::prelude::ActionRowExt::activate(&row);
            }
        }
        Press(label) => {
            let button = find::<gtk::Button>(dialog, &|b| {
                b.is_mapped() && b.label().as_deref() == Some(*label)
            });
            let check = find::<gtk::CheckButton>(dialog, &|b| {
                b.is_mapped() && b.label().as_deref() == Some(*label)
            });
            if let Some(button) = button {
                button.emit_clicked();
            } else if let Some(check) = check {
                check.set_active(true);
            }
        }
        Type(title, text) => {
            let row =
                find::<adw::EntryRow>(dialog, &|r| r.is_mapped() && r.title().starts_with(title));
            if let Some(row) = row {
                row.set_text(text);
            }
        }
    }
}

/// The answers only the settings ask for.
pub fn answer(world: World, method: &str, req: &[u8]) -> Option<Reply> {
    let method = method.strip_prefix("strims.").unwrap_or(method);
    let reply = match method {
        "vnic.v1.VNICFrontend.GetConfig" if world == World::Broken => {
            Reply::Error(ApiError::new("the node is out of coffee"))
        }
        "replication.v1.ReplicationFrontend.CreatePairingToken" => {
            Reply::value(&CreatePairingTokenResponse {
                token: Some(PairingToken {
                    auth: Some(ServerUserThing::default()),
                    networks: vec![network::Network {
                        alias: "slug".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            })
        }
        "network.v1.NetworkFrontend.ListAliasReservations" => {
            let name =
                |id, alias: &str, peer_key: &[u8], reserved_until| network::AliasReservation {
                    id,
                    alias: alias.into(),
                    peer_key: peer_key.to_vec(),
                    reserved_until,
                    ..Default::default()
                };
            let now = fixtures::EPOCH / 1000;
            Reply::value(&network::ListAliasReservationsResponse {
                alias_reservations: vec![
                    name(1, "widdlez", &[1; 32], i64::MAX / 1_000_000_000),
                    name(2, "old_name", &[], now + 14 * 86_400),
                    name(3, "nobody", &[], 0),
                ],
            })
        }
        "chat.v1.ChatServerFrontend.GetServer" => Reply::value(&chat::GetServerResponse {
            server: Some(chat::Server {
                id: 1,
                network_key: fixtures::network_key(1),
                room: Some(chat::Room {
                    name: "test".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        }),
        "chat.v1.ChatServerFrontend.ListEmotes" => {
            let mut emotes = fixtures::assets().emotes;
            // Its caller asks for the names and labels alone.
            for e in &mut emotes {
                e.images.clear();
                e.effects.clear();
            }
            Reply::value(&chat::ListEmotesResponse { emotes })
        }
        "chat.v1.ChatServerFrontend.GetEmote" => {
            let id = chat::GetEmoteRequest::decode(req).ok()?.id;
            Reply::value(&chat::GetEmoteResponse { emote: emote(id) })
        }
        "chat.v1.ChatServerFrontend.ListEmoteLabels" => {
            Reply::value(&chat::ListEmoteLabelsResponse {
                labels: vec!["animated".into(), "cute".into(), "static".into()],
            })
        }
        "chat.v1.ChatServerFrontend.ListModifiers" => {
            let mut modifiers = fixtures::assets().modifiers;
            for m in &mut modifiers {
                m.style_sheet = Some(style());
                m.extra_wrap_count = 1;
            }
            Reply::value(&chat::ListModifiersResponse { modifiers })
        }
        "video.v1.VideoChannelFrontend.List" => Reply::value(&video::VideoChannelListResponse {
            channels: channels(),
        }),
        "video.v1.VideoIngress.GetChannelURL" => {
            let id = video::VideoIngressGetChannelUrlRequest::decode(req)
                .ok()?
                .id;
            let key = format!("{id}-c3RvcnkgYm9vaw");
            Reply::value(&video::VideoIngressGetChannelUrlResponse {
                url: format!("rtmp://127.0.0.1:1935/live/{key}"),
                server_addr: "127.0.0.1:1935".into(),
                stream_key: key,
            })
        }
        "autoseed.v1.AutoseedFrontend.ListRules" => {
            let rule = |id, label: &str, network_key| autoseed::Rule {
                id,
                network_key,
                swarm_id: vec![u8::try_from(id).unwrap_or(0) * 37; 32],
                label: label.into(),
                ..Default::default()
            };
            Reply::value(&autoseed::ListRulesResponse {
                rules: vec![
                    rule(1, "Kyoto", fixtures::network_key(1)),
                    rule(2, "Old network", fixtures::network_key(99)),
                ],
            })
        }
        "debug.v1.Debug.ListMockStreams" => Reply::value(&debug::ListMockStreamsResponse {
            mock_streams: vec![debug::MockStream {
                id: 1,
                network_key: fixtures::network_key(1),
                bitrate_kbps: 6_000,
                segment_interval_ms: 1_000,
                timeout_ms: 600_000,
                started_at: fixtures::EPOCH * 1_000_000,
                segments: 60,
                bytes_written: 45_000_000,
                listing_id: Some(1),
                ..Default::default()
            }],
        }),
        _ => return None,
    };
    Some(reply)
}

fn style() -> StyleSheet {
    let scss = "@keyframes spin {\n  to { transform: rotate(1turn); }\n}\n\n.this {\n  animation: spin 1s infinite;\n}\n";
    StyleSheet {
        scss: scss.into(),
        css: scss.into(),
        assets: vec![Asset {
            name: "sparkle".into(),
            image: fixtures::png(fixtures::emote_png("ComfyCat")),
        }],
    }
}

fn emote(id: u64) -> Option<chat::Emote> {
    let mut emote = fixtures::assets().emotes.into_iter().find(|e| e.id == id)?;
    if emote.name == "NODDERS" {
        emote.effects.push(EmoteEffect {
            effect: Some(Effect::CustomCss(CustomCss {
                style_sheet: Some(style()),
                extra_wrap_count: 2,
                wrap_adjacent: true,
            })),
        });
    }
    Some(emote)
}

/// One of the profile's own, and one another device shares.
fn channels() -> Vec<VideoChannel> {
    let owners = [
        Owner::Local(Local {
            network_key: fixtures::network_key(1),
            ..Default::default()
        }),
        Owner::RemoteShare(RemoteShare {
            network_key: fixtures::network_key(2),
            server_addr: "ingress.example.com".into(),
            ..Default::default()
        }),
    ];
    fixtures::items()
        .into_iter()
        .zip(owners)
        .map(|(i, owner)| VideoChannel {
            id: i.id,
            owner: Some(owner),
            directory_listing_snippet: i.snippet,
            ..Default::default()
        })
        .collect()
}
