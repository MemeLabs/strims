// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A room with the web's modifiers, and emotes with styles of their own.

use std::path::Path;

use strims_proto::chat::v1::emote_effect::{CustomCss, DefaultModifiers, Effect};
use strims_proto::chat::v1::{self as chat, Emote, EmoteEffect, EmoteImage, EmoteScale, Message};
use strims_proto::r#type::Image;

use super::fixtures::{self, message};

/// The room's own emotes, besides the other room's.
pub const EMOTES: [&str; 4] = ["SwayPepe", "GoldDoggo", "Blinker", "NextToMe"];

const SWAY: &str = "
.this { animation: sway 1s infinite; filter: drop-shadow(0 0 3px #f0f); }
@keyframes sway { 0% { transform: rotate(-20deg); } 100% { transform: rotate(20deg); } }";
/// Tips over whichever emote is before it.
const NEXT: &str = ".this { opacity: 0.6; } :has(+ .this) { transform: rotate(-90deg); }";

fn read(path: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read(root.join(path)).unwrap_or_default()
}

fn small(v: Option<&serde_json::Value>) -> u32 {
    let n = v.and_then(serde_json::Value::as_u64);
    n.and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

/// The modifiers the web's stories have.
fn modifiers() -> Vec<chat::Modifier> {
    let data = read("crates/strims-emote/tests/data/modifiers.json");
    let all: Vec<serde_json::Value> = serde_json::from_slice(&data).unwrap_or_default();
    (300..)
        .zip(all)
        .map(|(id, m)| {
            let text = |key| m.get(key).and_then(|v| v.as_str()).unwrap_or_default();
            let lines = m.get("css").and_then(|v| v.as_array());
            let lines = lines.into_iter().flatten().filter_map(|l| l.as_str());
            let assets = m.get("assets").and_then(|v| v.as_object());
            let assets = assets.into_iter().flatten().map(|(name, size)| {
                let image = Image {
                    data: read(&format!("assets/chat/modifiers/{name}")),
                    width: small(size.get(0)),
                    height: small(size.get(1)),
                    ..Default::default()
                };
                chat::style_sheet::Asset {
                    name: name.clone(),
                    image: Some(image),
                }
            });
            chat::Modifier {
                id,
                name: text("name").into(),
                priority: small(m.get("priority")),
                extra_wrap_count: small(m.get("extra_wraps")),
                style_sheet: Some(chat::StyleSheet {
                    css: lines.collect::<Vec<_>>().join("\n"),
                    assets: assets.collect(),
                    ..Default::default()
                }),
                ..Default::default()
            }
        })
        .collect()
}

/// A GIF of two frames.
fn blinks() -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = gif::Encoder::new(&mut out, 32, 32, &[]).ok()?;
    encoder.set_repeat(gif::Repeat::Infinite).ok()?;
    for color in [[0xf6, 0x85, 0x4e], [0x00, 0xc2, 0xff]] {
        let mut frame = gif::Frame::from_rgb(32, 32, &color.repeat(32 * 32));
        frame.delay = 40;
        encoder.write_frame(&frame).ok()?;
    }
    drop(encoder);
    Some(out)
}

pub fn assets() -> chat::AssetBundle {
    let own = |css: &str| {
        Effect::CustomCss(CustomCss {
            style_sheet: Some(chat::StyleSheet {
                css: css.into(),
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    let gold = Effect::DefaultModifiers(DefaultModifiers {
        modifiers: vec!["gold".into()],
    });
    let gif = EmoteImage {
        data: blinks().unwrap_or_default(),
        width: 32,
        height: 32,
        scale: EmoteScale::EmoteScale1x.into(),
        ..Default::default()
    };
    let png = |name| EmoteImage {
        data: fixtures::emote_png(name),
        scale: EmoteScale::EmoteScale4x.into(),
        ..Default::default()
    };
    let looks = [
        (png("PEPE"), Some(own(SWAY))),
        (png("DOGGO"), Some(gold)),
        (gif, None),
        (png("ComfyCat"), Some(own(NEXT))),
    ];
    let emotes = EMOTES.iter().zip(looks).zip(500..);
    let mut bundle = fixtures::assets();
    bundle
        .emotes
        .extend(emotes.map(|((name, (image, effect)), id)| {
            Emote {
                id,
                server_id: 1,
                name: (*name).into(),
                images: vec![image],
                effects: effect
                    .into_iter()
                    .map(|effect| EmoteEffect {
                        effect: Some(effect),
                    })
                    .collect(),
                enable: true,
                ..Default::default()
            }
        }));
    bundle.modifiers = modifiers();
    bundle
}

/// Emotes with each modifier, some at once, and those with their own styles.
pub fn conversation() -> Vec<Message> {
    let each: Vec<String> = modifiers()
        .chunks(4)
        .map(|some| {
            let typed = some.iter().map(|m| format!("{0} PEPE:{0}", m.name));
            typed.collect::<Vec<_>>().join(" ")
        })
        .collect();
    let stacked = [
        "stacked PEPE:wide:spin PEPE:spin:wide PEPE:love:wide PeepoRun:angel:love:spin",
        "twice is once PEPE:wide:wide and unknown PEPE:nope PEPE",
        "|| hidden PEPE:gold || shown DOGGO:gold",
        "own SwayPepe GoldDoggo Blinker DOGGO NextToMe",
    ];
    let bodies = each.iter().map(String::as_str).chain(stacked);
    let nicks = ["soadsoap", "widdlez"].into_iter().cycle();
    let mut out: Vec<Message> = bodies
        .zip(nicks)
        .zip(0..)
        .map(|((body, nick), i)| message(nick, i * 17, body))
        .collect();
    out.push(message("tahley", 399, "PEPE:pride:wide"));
    out.push(fixtures::combo(400, "PEPE:pride:wide", 7));
    out
}
