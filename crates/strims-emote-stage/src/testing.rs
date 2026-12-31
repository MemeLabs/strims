// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the tests build rooms from.

// Tests panic on failure by design.
#![allow(clippy::unwrap_used)]

use strims_proto::chat::v1::emote_effect::{CustomCss, DefaultModifiers, Effect, SpriteAnimation};
use strims_proto::chat::v1::style_sheet::Asset;
use strims_proto::chat::v1::{AssetBundle, Emote, EmoteEffect, EmoteImage, Modifier, StyleSheet};
use strims_proto::r#type::Image;

pub fn png(width: u32, height: u32) -> Vec<u8> {
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| [(i % width * 9) as u8, (i / width * 9) as u8, 90, 255])
        .collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

pub fn emote(id: u64, name: &str, effects: Vec<Effect>) -> Emote {
    let frames = effects.iter().find_map(|e| match e {
        Effect::SpriteAnimation(s) => Some(s.frame_count),
        _ => None,
    });
    let image = EmoteImage {
        data: png(20 * frames.unwrap_or(1), 20),
        ..EmoteImage::default()
    };
    let effect = |e| EmoteEffect { effect: Some(e) };
    Emote {
        id,
        name: name.to_owned(),
        images: vec![image],
        effects: effects.into_iter().map(effect).collect(),
        ..Emote::default()
    }
}

pub fn sprite(frame_count: u32, duration_ms: u32) -> Effect {
    Effect::SpriteAnimation(SpriteAnimation {
        frame_count,
        duration_ms,
        iteration_count: 1,
        loop_forever: true,
        ..SpriteAnimation::default()
    })
}

pub fn own(css: &str) -> Effect {
    Effect::CustomCss(CustomCss {
        style_sheet: Some(sheet(css)),
        ..CustomCss::default()
    })
}

pub fn defaults(names: &[&str]) -> Effect {
    Effect::DefaultModifiers(DefaultModifiers {
        modifiers: names.iter().map(|&n| n.to_owned()).collect(),
    })
}

fn sheet(css: &str) -> StyleSheet {
    let image = Image {
        data: b"<svg/>".to_vec(),
        width: 8,
        height: 8,
        ..Image::default()
    };
    StyleSheet {
        css: css.to_owned(),
        assets: vec![Asset {
            name: "a.svg".to_owned(),
            image: Some(image),
        }],
        ..StyleSheet::default()
    }
}

pub fn modifier(id: u64, name: &str, css: &str) -> Modifier {
    Modifier {
        id,
        name: name.to_owned(),
        style_sheet: Some(sheet(css)),
        ..Modifier::default()
    }
}

pub fn bundle(emotes: Vec<Emote>, modifiers: Vec<Modifier>) -> AssetBundle {
    AssetBundle {
        emotes,
        modifiers,
        ..AssetBundle::default()
    }
}

pub fn delta(bundle: AssetBundle) -> AssetBundle {
    AssetBundle {
        is_delta: true,
        ..bundle
    }
}
