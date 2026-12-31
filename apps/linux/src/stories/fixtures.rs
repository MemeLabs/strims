// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the stories show: the web storybook's pictures and emotes
//! (src/devtools/mocks), read from the checkout, in made-up rooms.

use std::path::Path;

use data_encoding::BASE64_NOPAD;
use prost::Message as _;
use strims_proto::auth::v1 as auth;
use strims_proto::autoseed::v1 as autoseed;
use strims_proto::chat::v1::emote_effect::{Effect, SpriteAnimation};
use strims_proto::chat::v1::message::entities::{
    Bounds, CodeBlock, Emote as EmoteEntity, GenericEntity, Link, Nick, Spoiler, Tag as TagEntity,
};
use strims_proto::chat::v1::message::{DirectoryRef, Entities};
use strims_proto::chat::v1::{self as chat, Emote, EmoteEffect, EmoteImage, EmoteScale, Message};
use strims_proto::debug::v1 as debug;
use strims_proto::network::v1::bootstrap;
use strims_proto::network::v1::directory::frontend_watch_listings_response::{
    Change, Event as ListingsEvent, event,
};
use strims_proto::network::v1::directory::{
    self, FrontendWatchListingsResponse, Listing, ListingRendition, ListingSnippet,
    ListingSnippetImage, NetworkListings, NetworkListingsItem, listing, listing_snippet_image,
};
use strims_proto::network::v1::{
    self as network, NetworkEvent, WatchNetworksResponse, network_event,
};
use strims_proto::notification::v1 as notification;
use strims_proto::profile::v1 as profile;
use strims_proto::r#type::{Certificate, CertificateBody, Image, ImageType};
use strims_proto::video::v1 as video;
use strims_proto::vnic::v1 as vnic;

use super::styled;
use crate::api::{Api, ApiError, Reply};

/// The stories' time: 2026-06-01 20:00 UTC, in ms.
pub const EPOCH: i64 = 1_780_344_000_000;
pub const OWN_KEY: [u8; 32] = [200; 32];

const NETWORKS: [(&str, &str); 6] = [
    ("Test Network", "AOCFace"),
    ("Strims", "BasedGod"),
    ("Comfy Corner", "ComfyApe"),
    ("Late Night", "ComfyCat"),
    ("Speedrun Club", "ComfyDog"),
    ("Film Society", ""),
];

/// Emotes, and the frames and loop time of the animated ones.
const EMOTES: [(&str, u32, u32); 16] = [
    ("PEPE", 0, 0),
    ("PepeLaugh", 0, 0),
    ("FerretLOL", 0, 0),
    ("ComfyFerret", 0, 0),
    ("ComfyDog", 0, 0),
    ("ComfyCat", 0, 0),
    ("ComfyApe", 0, 0),
    ("AngelThump", 0, 0),
    ("BOOMER", 0, 0),
    ("COPIUM", 0, 0),
    ("DOGGO", 0, 0),
    ("DaFeels", 0, 0),
    ("AYAYA", 0, 0),
    ("NODDERS", 4, 320),
    ("PeepoRun", 6, 500),
    ("TANTIES", 10, 1400),
];

const NICKS: [&str; 8] = [
    "soadsoap",
    "widdlez",
    "KartoffelKopf",
    "biscophan",
    "jbpratt",
    "tahley",
    "Nept",
    "Of_Odin",
];

const STREAMS: [(&str, &str, &str, u32); 10] = [
    (
        "Stroll through Kyoto at night",
        "Alphamaxnova1",
        "02.jpg",
        1_200,
    ),
    ("Any% practice, then races", "speedy_g", "03.jpg", 412),
    ("Cooking dumplings", "nonna", "04.jpg", 96),
    ("Lo-fi beats and rain", "beats", "05.jpg", 3_400),
    ("Chess with viewers", "rook_and_roll", "06.jpg", 51),
    ("Restoring a 1970s synth", "solderhead", "08.jpg", 27),
    ("Ferret cam", "ferretlol", "11.jpg", 18),
    (
        "Late night cinema: a very long title that no tile has the width for",
        "filmsoc",
        "14.jpg",
        9,
    ),
    ("Painting miniatures", "tinybrush", "19.jpg", 4),
    ("", "nothumb", "", 0),
];

fn mock(path: &str) -> Vec<u8> {
    let mocks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/devtools/mocks");
    std::fs::read(mocks.join(path)).unwrap_or_default()
}

pub(super) fn emote_png(name: &str) -> Vec<u8> {
    let animated = EMOTES
        .iter()
        .any(|(n, frames, _)| *n == name && *frames > 0);
    let kind = if animated { "animated" } else { "static" };
    mock(&format!("chat/emotes/{kind}/{name}.png"))
}

pub(super) fn png(data: Vec<u8>) -> Option<Image> {
    (!data.is_empty()).then(|| Image {
        r#type: ImageType::Png.into(),
        data,
        ..Default::default()
    })
}

pub fn network_key(i: u64) -> Vec<u8> {
    vec![u8::try_from(i).unwrap_or(0); 32]
}

pub fn peer_key(nick: &str) -> Vec<u8> {
    let mut key = nick.as_bytes().to_vec();
    key.resize(32, 0);
    key
}

pub fn network_named(id: u64, name: &str) -> network::Network {
    let cert = |body: CertificateBody, parent| Certificate {
        body: body.encode_to_vec(),
        parent,
        ..Default::default()
    };
    let root = cert(
        CertificateBody {
            key: network_key(id),
            subject: name.into(),
            ..Default::default()
        },
        None,
    );
    let leaf = CertificateBody {
        key: OWN_KEY.to_vec(),
        not_after: (EPOCH / 1000 + 14 * 86_400).cast_unsigned(),
        ..Default::default()
    };
    network::Network {
        id,
        certificate: Some(cert(leaf, Some(Box::new(root)))),
        alias: "slug".into(),
        owned: id == 1,
        server_config: (id == 1).then(|| network::ServerConfig {
            name: name.into(),
            icon: png(emote_png("AOCFace")),
            directory: Some(directory::ServerConfig {
                integrations: Some(directory::server_config::Integrations {
                    swarm: Some(directory::server_config::integrations::Swarm { enable: true }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn networks() -> impl Iterator<Item = (u64, &'static str, &'static str)> {
    (1..)
        .zip(NETWORKS)
        .map(|(id, (name, icon))| (id, name, icon))
}

/// Finds the entities the server's parser would in a message whose words
/// say what they are: emotes and nicks by name, `>` first, `||`, backticks,
/// links and `nsfw`.
pub fn message(nick: &str, at_secs: i64, body: &str) -> Message {
    let chars = |s: &str| u32::try_from(s.chars().count()).unwrap_or(0);
    let mut e = Entities::default();
    let mut start = 0;
    for word in body.split(' ') {
        let bounds = Some(Bounds {
            start,
            end: start + chars(word),
        });
        let name = word.trim_start_matches('@');
        let mut code = word.split(':');
        let emote = code.next().unwrap_or_default();
        if EMOTES.iter().any(|(n, ..)| *n == emote) || styled::EMOTES.contains(&emote) {
            e.emotes.push(EmoteEntity {
                bounds,
                name: emote.into(),
                modifiers: code.map(str::to_owned).collect(),
                ..Default::default()
            });
        } else if NICKS.contains(&name) || name == "slug" {
            e.nicks.push(Nick {
                bounds,
                nick: name.into(),
                peer_key: if name == "slug" {
                    OWN_KEY.to_vec()
                } else {
                    peer_key(name)
                },
                ..Default::default()
            });
        } else if word.starts_with("https://") {
            e.links.push(Link {
                bounds,
                url: word.into(),
            });
        } else if word == "nsfw" {
            e.tags.push(TagEntity {
                bounds,
                name: word.into(),
            });
        }
        start += chars(word) + 1;
    }
    let fenced = |fence: &str| {
        let mut found = body.match_indices(fence).map(|(at, _)| at);
        let (from, to) = (found.next()?, found.next()?);
        let at = |byte| chars(body.get(..byte).unwrap_or_default());
        Some(Bounds {
            start: at(from),
            end: at(to) + chars(fence),
        })
    };
    if let Some(bounds) = fenced("||") {
        e.spoilers.push(Spoiler {
            bounds: Some(bounds),
        });
    }
    if let Some(bounds) = fenced("`") {
        e.code_blocks.push(CodeBlock {
            bounds: Some(bounds),
        });
    }
    let whole = || {
        Some(Bounds {
            start: 0,
            end: chars(body),
        })
    };
    if body.starts_with('>') {
        e.green_text = Some(GenericEntity { bounds: whole() });
    }
    let me = body.strip_prefix("/me ");
    if let Some(action) = me {
        let mut m = message(nick, at_secs, action);
        if let Some(e) = &mut m.entities {
            e.self_message = Some(GenericEntity {
                bounds: Some(Bounds {
                    start: 0,
                    end: chars(action),
                }),
            });
        }
        return m;
    }
    let viewed = NICKS.iter().position(|n| *n == nick).filter(|i| i % 2 == 0);
    Message {
        server_time: EPOCH + at_secs * 1000,
        peer_key: if nick == "slug" {
            OWN_KEY.to_vec()
        } else {
            peer_key(nick)
        },
        nick: nick.into(),
        body: body.into(),
        entities: Some(e),
        viewed_listing: viewed.map(|i| DirectoryRef {
            directory_id: 1,
            network_key: network_key(1),
            listing: items().get(i).and_then(|i| i.listing.clone()),
            theme_color: [0x4a_90d9, 0, 0xd9_4a7a, 0, 0x4a_d98b]
                .get(i)
                .copied()
                .unwrap_or(0),
        }),
    }
}

/// A message that takes a combo on `name` to `hits`.
pub fn combo(at_secs: i64, name: &str, hits: u32) -> Message {
    let mut m = message("tahley", at_secs, name);
    if let Some(e) = m.entities.as_mut().and_then(|e| e.emotes.first_mut()) {
        e.combo = hits;
        e.can_combo = true;
    }
    m
}

pub fn conversation() -> Vec<Message> {
    let mut messages: Vec<Message> = [
        ("widdlez", "either that or he's just mad about the memes"),
        ("Of_Odin", "not sure if gunshots or car exhaust"),
        ("soadsoap", "Run boy run PeepoRun they're trying to catch you PeepoRun"),
        ("widdlez", "@soadsoap can he realistically run with all the initiatives he's pushing"),
        ("soadsoap", "Oh god"),
        ("soadsoap", "Worst timeline"),
        ("KartoffelKopf", ">implying the timeline gets better"),
        ("slug", "I'd vote for a FerretLOL"),
        ("biscophan", "@slug same ComfyFerret"),
        ("jbpratt", "the ending: || the dog was the mayor DOGGO all along || no way"),
        ("jbpratt", "run `cargo test` before you push"),
        ("Nept", "https://example.com/a/very/long/path/that/goes/on/and/on/and/on/until/nobody/reads/it?query=1"),
        ("Nept", "nsfw https://example.com/cats"),
        ("tahley", "/me waves AngelThump"),
        ("soadsoap", "tahley we stay hungry NODDERS we devour NODDERS put in the work NODDERS"),
        ("widdlez", "héllo wörld 🎉 ünïcode is fine PepeLaugh"),
    ]
    .iter()
    .zip(0..)
    .map(|((nick, body), i)| message(nick, i * 17, body))
    .collect();
    messages.push(message("Nept", 298, "ComfyDog"));
    messages.extend([combo(299, "ComfyDog", 6), combo(300, "ComfyDog", 7)]);
    messages
}

pub fn assets() -> chat::AssetBundle {
    let emotes = (1..)
        .zip(EMOTES)
        .map(|(id, (name, frames, duration))| Emote {
            id,
            server_id: 1,
            name: name.into(),
            images: vec![EmoteImage {
                data: emote_png(name),
                file_type: chat::EmoteFileType::FileTypePng.into(),
                scale: EmoteScale::EmoteScale4x.into(),
                ..Default::default()
            }],
            effects: (frames > 0)
                .then(|| EmoteEffect {
                    effect: Some(Effect::SpriteAnimation(SpriteAnimation {
                        frame_count: frames,
                        duration_ms: duration,
                        iteration_count: 2,
                        loop_forever: true,
                        ..Default::default()
                    })),
                })
                .into_iter()
                .collect(),
            labels: vec![if frames > 0 { "animated" } else { "static" }.into()],
            contributor: (name == "AngelThump").then(|| chat::EmoteContributor {
                name: "memer".into(),
                link: "https://example.com/memer".into(),
            }),
            enable: name != "BOOMER",
        });
    chat::AssetBundle {
        room: Some(chat::Room {
            name: "test".into(),
            ..Default::default()
        }),
        emotes: emotes.collect(),
        modifiers: vec![chat::Modifier {
            id: 100,
            name: "spin".into(),
            priority: 1,
            ..Default::default()
        }],
        tags: vec![chat::Tag {
            id: 200,
            name: "nsfw".into(),
            color: "#ff0000".into(),
            sensitive: true,
            ..Default::default()
        }],
        ..Default::default()
    }
}

pub fn embed() -> Listing {
    Listing {
        content: Some(listing::Content::Embed(listing::Embed {
            service: listing::embed::Service::DirectoryListingEmbedServiceTwitchStream.into(),
            id: "psrngafk".into(),
            ..Default::default()
        })),
    }
}

/// The streams of network 1, the last an embed.
pub fn items() -> Vec<NetworkListingsItem> {
    let snippet_image = |data: Vec<u8>| {
        (!data.is_empty()).then(|| ListingSnippetImage {
            source_oneof: Some(listing_snippet_image::SourceOneof::Image(Image {
                data,
                ..Default::default()
            })),
        })
    };
    let units = "video/x.strims-units;codecs=\"avc1.64001f,mp4a.40.2\"";
    let rendition = |i: u64, height| ListingRendition {
        mime_type: units.into(),
        swarm_uri: format!("magnet:?xt=urn:ppspp:{i}-{height}"),
        height,
        width: height * 16 / 9,
        frame_rate: 60.0,
        ..Default::default()
    };
    (1..)
        .zip(STREAMS)
        .map(
            |(id, (title, channel, thumbnail, count))| NetworkListingsItem {
                id,
                listing: Some(if id == 10 {
                    embed()
                } else {
                    Listing {
                        content: Some(listing::Content::Media(listing::Media {
                            mime_type: units.into(),
                            swarm_uri: format!("magnet:?xt=urn:ppspp:{id}-1080"),
                        })),
                    }
                }),
                snippet: Some(ListingSnippet {
                    title: title.into(),
                    channel_name: channel.into(),
                    user_count: u64::from(count) * 3,
                    live: true,
                    thumbnail: match thumbnail {
                        "" => None,
                        name => snippet_image(mock(&format!("directory/images/{name}"))),
                    },
                    channel_logo: snippet_image(match id % 3 {
                        0 => Vec::new(),
                        1 => emote_png("ComfyApe"),
                        _ => emote_png("ComfyDog"),
                    }),
                    renditions: vec![rendition(id, 1080), rendition(id, 720), rendition(id, 480)],
                    ..Default::default()
                }),
                user_count: count,
                ..Default::default()
            },
        )
        .collect()
}

/// Streams that only a search finds: a title of many lines' length, and one
/// written from right to left.
fn long_titles() -> impl Iterator<Item = NetworkListingsItem> {
    let long = "A marathon of everything ".repeat(20);
    [
        (101, long, "marathon".to_owned()),
        (102, "מבשלים כופתאות marathon".to_owned(), "סבתא".to_owned()),
    ]
    .into_iter()
    .map(|(id, title, channel_name)| NetworkListingsItem {
        id,
        listing: Some(embed()),
        snippet: Some(ListingSnippet {
            title,
            channel_name,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn listings(listings: Vec<NetworkListingsItem>) -> FrontendWatchListingsResponse {
    FrontendWatchListingsResponse {
        events: vec![ListingsEvent {
            event: Some(event::Event::Change(Change {
                listings: Some(NetworkListings {
                    network: Some(directory::Network {
                        id: 1,
                        name: "Test Network".into(),
                        key: network_key(1),
                    }),
                    listings,
                }),
            })),
        }],
    }
}

fn rooms() -> Vec<NetworkListingsItem> {
    [("test", 34), ("spoilers", 3), ("music", 1)]
        .into_iter()
        .zip(101..)
        .map(|((name, user_count), id)| NetworkListingsItem {
            id,
            listing: Some(Listing {
                content: Some(listing::Content::Chat(listing::Chat {
                    key: vec![u8::try_from(id).unwrap_or(0); 32],
                    name: name.into(),
                })),
            }),
            user_count,
            ..Default::default()
        })
        .collect()
}

/// The room every story of a room opens.
pub const ROOM_KEY: [u8; 32] = [101; 32];

fn whispers(nick: &str) -> Vec<chat::WhisperRecord> {
    use chat::MessageState::{Delivered, Enqueued, Failed, Read};
    [
        (nick, "hey, are you around later?", Read),
        ("slug", "yes! after nine", Delivered),
        (nick, "great PEPE", Read),
        ("slug", "bringing snacks", Failed),
        ("slug", "ComfyDog", Enqueued),
    ]
    .into_iter()
    .zip(1..)
    .map(|((from, body, state), id)| chat::WhisperRecord {
        id,
        peer_key: peer_key(nick),
        state: state.into(),
        message: Some(message(from, id.cast_signed() * 40, body)),
        ..Default::default()
    })
    .collect()
}

fn thread(nick: &str, unread_count: u32, at: i64) -> chat::WhisperThread {
    chat::WhisperThread {
        id: u64::from(unread_count),
        peer_key: peer_key(nick),
        alias: nick.into(),
        unread_count,
        last_message_time: EPOCH + at,
        ..Default::default()
    }
}

/// The code of an invite from jbpratt to the network `id`.
pub fn invite_code(id: u64, network: &str) -> String {
    let cert = |key, subject: &str, days: i64, parent| Certificate {
        body: CertificateBody {
            key,
            subject: subject.into(),
            not_after: (crate::ui::still::now() + days * 86_400).cast_unsigned(),
            ..Default::default()
        }
        .encode_to_vec(),
        parent,
        ..Default::default()
    };
    let root = cert(network_key(id), network, 365, None);
    let inviter = cert(peer_key("jbpratt"), "jbpratt", 14, Some(Box::new(root)));
    let client = |url: &str| bootstrap::BootstrapClient {
        client_options: Some(
            bootstrap::bootstrap_client::ClientOptions::WebsocketOptions(
                bootstrap::BootstrapClientWebSocketOptions {
                    url: url.into(),
                    ..Default::default()
                },
            ),
        ),
        ..Default::default()
    };
    let invitation = network::InvitationV0 {
        certificate: Some(cert(vec![7; 32], "", 7, Some(Box::new(inviter)))),
        bootstrap_clients: vec![
            client("wss://bootstrap.example.com/link"),
            client("ws://127.0.0.1:8083/link"),
        ],
        ..Default::default()
    };
    BASE64_NOPAD.encode(
        &network::Invitation {
            version: 0,
            data: invitation.encode_to_vec(),
        }
        .encode_to_vec(),
    )
}

/// The token of a profile, as its other device shows it.
pub fn pairing_token(name: &str) -> String {
    let token = auth::PairingToken {
        auth: Some(auth::ServerUserThing::default()),
        profile: Some(profile::Profile {
            name: name.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    BASE64_NOPAD.encode(&token.encode_to_vec())
}

/// The full world's API, but for the calls `f` answers.
pub fn api_over(f: impl Fn(&str, &[u8]) -> Option<Reply> + 'static) -> Api {
    Api::mock(move |method, req| f(method, req).unwrap_or_else(|| answer(World::Full, method)))
}

/// An API that raises a notification of each kind now, and an old one.
pub fn notifying() -> Api {
    use notification::notification::Status;
    let now = gtk::glib::real_time() / 1000;
    let notes = [
        (Status::Info, now - 60_000, "Raised a while ago", ""),
        (Status::Info, now, "Network joined", ""),
        (Status::Success, now, "", "Token copied to clipboard"),
        (
            Status::Warning,
            now,
            "Certificate expires soon",
            "Test Network's certificate renews in 2 days.",
        ),
        (
            Status::Error,
            now,
            "Stream failed",
            "rpc error: no peers answered",
        ),
    ];
    let events: Vec<Vec<u8>> = (1..)
        .zip(notes)
        .map(|(id, (status, created_at, title, message))| {
            raised(notification::Notification {
                id,
                created_at,
                status: status.into(),
                title: title.into(),
                message: message.into(),
                ..Default::default()
            })
        })
        .collect();
    api_over(move |method, _| {
        (method == "strims.notification.v1.NotificationFrontend.Watch")
            .then(|| Reply::Values(events.clone()))
    })
}

/// A notification as its watch sends it.
pub fn raised(n: notification::Notification) -> Vec<u8> {
    notification::WatchResponse {
        event: Some(notification::Event {
            body: Some(notification::event::Body::Notification(n)),
        }),
    }
    .encode_to_vec()
}

/// What a story's mock leaves out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum World {
    #[default]
    Full,
    /// On networks where nothing is.
    Quiet,
    /// A new profile, on no network.
    New,
    /// Where every change fails.
    Broken,
    /// Whose rooms have the web's modifiers.
    Styled,
}

/// The mock's API: enough of a node's answers for every view.
pub fn api(world: World) -> Api {
    Api::mock(move |method, req| reply(world, method, req))
}

/// The answer the mock's API gives a call.
pub fn reply(world: World, method: &str, req: &[u8]) -> Reply {
    super::settings::answer(world, method, req).unwrap_or_else(|| answer(world, method))
}

/// The mock's answer to a method's first call.
#[allow(clippy::too_many_lines)]
pub fn answer(world: World, method: &str) -> Reply {
    let method = method.strip_prefix("strims.").unwrap_or(method);
    let some = world != World::New;
    let full = !matches!(world, World::New | World::Quiet);
    match method {
        "network.v1.NetworkFrontend.Watch" => {
            let start = networks().filter(|_| some).map(|(id, name, _)| {
                WatchNetworksResponse {
                    event: Some(NetworkEvent {
                        body: Some(network_event::Body::NetworkStart(
                            network_event::NetworkStart {
                                network: Some(network_named(id, name)),
                                peer_count: 1 << (id - 1),
                            },
                        )),
                    }),
                }
                .encode_to_vec()
            });
            Reply::Values(start.collect())
        }
        "network.v1.directory.DirectoryFrontend.WatchAssetBundles" => Reply::Values(
            networks()
                .filter(|(.., icon)| some && !icon.is_empty())
                .map(|(id, _, icon)| {
                    directory::FrontendWatchAssetBundlesResponse {
                        network_id: id,
                        network_key: network_key(id),
                        asset_bundle: Some(directory::AssetBundle {
                            icon: png(emote_png(icon)),
                            ..Default::default()
                        }),
                    }
                    .encode_to_vec()
                })
                .collect(),
        ),
        "network.v1.directory.DirectoryFrontend.WatchListings" => {
            let mut all = if full { items() } else { Vec::new() };
            all.extend(rooms().into_iter().filter(|_| full));
            Reply::value(&listings(all))
        }
        "network.v1.directory.DirectoryFrontend.GetListings" => {
            let network = |id, name: &str, listings| NetworkListings {
                network: Some(directory::Network {
                    id,
                    name: name.into(),
                    key: network_key(id),
                }),
                listings,
            };
            let on = |other| {
                let items = items().into_iter().chain(long_titles());
                let items = items.filter(|i| full && (i.id == 2) == other);
                items.collect()
            };
            Reply::value(&directory::FrontendGetListingsResponse {
                listings: vec![
                    network(1, "Test Network", on(false)),
                    network(5, "Speedrun Club", on(true)),
                ],
            })
        }
        "network.v1.directory.DirectoryFrontend.GetListing" => {
            let item = items().into_iter().next().unwrap_or_default();
            Reply::value(&directory::FrontendGetListingResponse {
                id: item.id,
                listing: item.listing,
                snippet: item.snippet,
                user_count: item.user_count,
                ..Default::default()
            })
        }
        "network.v1.directory.DirectoryFrontend.Join" => {
            Reply::value(&directory::FrontendJoinResponse { id: 1 })
        }
        "network.v1.directory.DirectoryFrontend.Publish" => {
            Reply::value(&directory::FrontendPublishResponse { id: 10 })
        }
        "network.v1.directory.DirectoryFrontend.GetUsers" => {
            Reply::value(&directory::FrontendGetUsersResponse {
                users: NICKS
                    .iter()
                    .filter(|_| full)
                    .map(|n| directory::frontend_get_users_response::User {
                        aliases: vec![directory::frontend_get_users_response::Alias {
                            alias: (*n).into(),
                            // One isn't on the user's first network.
                            network_ids: vec![if *n == "Nept" { 2 } else { 1 }],
                        }],
                        peer_key: peer_key(n),
                    })
                    .collect(),
                networks: networks()
                    .map(|(id, name, _)| {
                        let network = directory::Network {
                            id,
                            name: name.into(),
                            key: network_key(id),
                        };
                        (id, network)
                    })
                    .collect(),
            })
        }
        "network.v1.directory.DirectoryFrontend.WatchListingUsers" => {
            Reply::value(&directory::FrontendWatchListingUsersResponse {
                users: NICKS
                    .iter()
                    .zip(1..)
                    .map(
                        |(n, id)| directory::frontend_watch_listing_users_response::User {
                            id,
                            alias: (*n).into(),
                            peer_key: peer_key(n),
                        },
                    )
                    .collect(),
                ..Default::default()
            })
        }
        "chat.v1.ChatFrontend.OpenClient" => {
            use chat::open_client_response::{Body, Open, ServerEvents};
            let response = |body| chat::OpenClientResponse { body: Some(body) }.encode_to_vec();
            let (assets, messages) = match world {
                World::Styled => (styled::assets(), styled::conversation()),
                _ => (assets(), conversation()),
            };
            let events = messages
                .into_iter()
                .map(|m| chat::ServerEvent {
                    body: Some(chat::server_event::Body::Message(m)),
                })
                .collect();
            Reply::Values(vec![
                response(Body::Open(Open::default())),
                response(Body::AssetBundle(assets)),
                response(Body::ServerEvents(ServerEvents { events })),
            ])
        }
        "chat.v1.ChatFrontend.WatchUIConfig" => Reply::value(&chat::WatchUiConfigResponse {
            config: Some(chat::watch_ui_config_response::Config::UiConfig(
                crate::chat::default_config(),
            )),
        }),
        "chat.v1.ChatFrontend.WatchWhispers" => Reply::Values(
            [thread("jbpratt", 2, 9), thread("tahley", 0, 5)]
                .into_iter()
                .filter(|_| full)
                .map(|t| {
                    chat::WatchWhispersResponse {
                        peer_key: t.peer_key.clone(),
                        body: Some(chat::watch_whispers_response::Body::ThreadUpdate(t)),
                    }
                    .encode_to_vec()
                })
                .collect(),
        ),
        "chat.v1.ChatFrontend.ListWhispers" => Reply::value(&chat::ListWhispersResponse {
            thread: Some(thread("jbpratt", 0, 9)),
            whispers: whispers("jbpratt"),
        }),
        // Streams with nothing to say, or whose words are the player's.
        "notification.v1.NotificationFrontend.Watch" | "video.v1.Egress.OpenStream" => {
            Reply::Pending
        }

        "network.v1.NetworkFrontend.List" => Reply::value(&network::ListNetworksResponse {
            networks: networks()
                .filter(|_| some)
                .map(|(id, name, _)| network_named(id, name))
                .collect(),
        }),
        "network.v1.NetworkFrontend.Get" => Reply::value(&network::GetNetworkResponse {
            network: Some(network_named(1, "Test Network")),
        }),
        "network.v1.NetworkFrontend.ListPeers" => Reply::value(&network::ListPeersResponse {
            peers: NICKS
                .iter()
                .zip(1..)
                .map(|(n, id)| network::Peer {
                    id,
                    alias: (*n).into(),
                    created_at: EPOCH / 1000 - i64::try_from(id).unwrap_or(0) * 90_000,
                    is_banned: id == 3,
                    ..Default::default()
                })
                .collect(),
        }),
        "network.v1.NetworkFrontend.ListAliasReservations" => {
            Reply::value(&network::ListAliasReservationsResponse {
                alias_reservations: vec![network::AliasReservation {
                    id: 1,
                    alias: "old_name".into(),
                    reserved_until: i64::from(u32::MAX),
                    ..Default::default()
                }],
            })
        }
        "network.v1.bootstrap.BootstrapFrontend.ListClients" => {
            let client = |id, url: &str| bootstrap::BootstrapClient {
                id,
                client_options: Some(
                    bootstrap::bootstrap_client::ClientOptions::WebsocketOptions(
                        bootstrap::BootstrapClientWebSocketOptions {
                            url: url.into(),
                            ..Default::default()
                        },
                    ),
                ),
                ..Default::default()
            };
            Reply::value(&bootstrap::ListBootstrapClientsResponse {
                bootstrap_clients: vec![
                    client(1, "wss://bootstrap.example.com/link"),
                    client(2, "ws://127.0.0.1:8083/link"),
                ],
            })
        }
        "network.v1.bootstrap.BootstrapFrontend.ListPeers" => {
            Reply::value(&bootstrap::ListBootstrapPeersResponse {
                peers: vec![bootstrap::BootstrapPeer {
                    peer_id: 1,
                    label: "bootstrap.example.com".into(),
                }],
            })
        }
        "profile.v1.ProfileFrontend.ListDevices" => {
            let device = |id, name: &str, os: &str| profile::Device {
                id,
                device: name.into(),
                os: os.into(),
                last_login: EPOCH / 1000 - 3600,
                ..Default::default()
            };
            Reply::value(&profile::ListDevicesResponse {
                devices: vec![
                    device(1, "workstation", "linux"),
                    device(2, "phone", "android"),
                ],
                current_device: Some(device(1, "workstation", "linux")),
            })
        }
        "chat.v1.ChatServerFrontend.ListServers" => Reply::value(&chat::ListServersResponse {
            servers: vec![chat::Server {
                id: 1,
                network_key: network_key(1),
                room: Some(chat::Room {
                    name: "test".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
        }),
        "chat.v1.ChatServerFrontend.ListEmotes" => Reply::value(&chat::ListEmotesResponse {
            emotes: assets().emotes,
        }),
        "chat.v1.ChatServerFrontend.ListModifiers" => Reply::value(&chat::ListModifiersResponse {
            modifiers: assets().modifiers,
        }),
        "chat.v1.ChatServerFrontend.ListTags" => Reply::value(&chat::ListTagsResponse {
            tags: assets().tags,
        }),
        "video.v1.VideoIngress.GetConfig" => Reply::value(&video::VideoIngressGetConfigResponse {
            config: Some(video::VideoIngressConfig {
                enabled: true,
                server_addr: "127.0.0.1:1935".into(),
                ..Default::default()
            }),
        }),
        "video.v1.VideoChannelFrontend.List" => Reply::value(&video::VideoChannelListResponse {
            channels: items()
                .into_iter()
                .take(2)
                .map(|i| video::VideoChannel {
                    id: i.id,
                    directory_listing_snippet: i.snippet,
                    ..Default::default()
                })
                .collect(),
        }),
        "autoseed.v1.AutoseedFrontend.ListRules" => Reply::value(&autoseed::ListRulesResponse {
            rules: vec![autoseed::Rule {
                id: 1,
                network_key: network_key(1),
                swarm_id: vec![7; 32],
                label: "Kyoto".into(),
                ..Default::default()
            }],
        }),
        "vnic.v1.VNICFrontend.GetConfig" => Reply::value(&vnic::GetConfigResponse {
            config: Some(vnic::Config {
                max_upload_bytes_per_second: 6_250_000,
                max_peers: 25,
            }),
        }),
        "debug.v1.Debug.ListMockStreams" => Reply::value(&debug::ListMockStreamsResponse {
            mock_streams: vec![debug::MockStream {
                id: 1,
                bitrate_kbps: 6_000,
                started_at: EPOCH * 1_000_000,
                bytes_written: 45_000_000,
                ..Default::default()
            }],
        }),
        "metrics.v1.MetricsFrontend.WatchMetrics" if world != World::Broken => {
            super::monitor::watch(world)
        }
        // The rest answer with their defaults: a message of no bytes.
        _ if world == World::Broken => Reply::Error(ApiError::new("the node is out of coffee")),
        _ => Reply::Values(vec![Vec::new()]),
    }
}
