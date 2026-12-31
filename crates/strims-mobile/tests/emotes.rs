// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The emotes through the calls an app makes.

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use prost::Message;
use strims_mobile::{
    EmoteFrames, EmoteGlyph, EmoteHost, EmoteLine, EmoteLineMetrics, EmotePiece, EmoteShow,
    EmoteSize, EmoteStage,
};
use strims_proto::chat::v1::{AssetBundle, Emote, EmoteImage, Modifier, StyleSheet};

struct Host {
    woken: Sender<()>,
    glyphs: AtomicUsize,
}

impl EmoteHost for Host {
    fn wake(&self) {
        let _ = self.woken.send(());
    }

    fn glyph(&self, _: String, size: f32) -> Option<EmoteGlyph> {
        self.glyphs.fetch_add(1, Ordering::Relaxed);
        let side = size as u32;
        Some(EmoteGlyph {
            width: side,
            height: side,
            pixels: vec![255; (side * side * 4) as usize],
            left: 0.0,
            top: size,
            advance: size,
        })
    }

    fn line(&self, size: f32) -> EmoteLineMetrics {
        EmoteLineMetrics {
            ascent: size,
            descent: 0.0,
        }
    }
}

const SHOW: EmoteShow = EmoteShow {
    animate_forever: true,
    modifiers: true,
    motion: true,
};

fn stage() -> (Arc<EmoteStage>, Arc<Host>, Receiver<()>) {
    let (woken, waking) = channel();
    let host = Arc::new(Host {
        woken,
        glyphs: AtomicUsize::new(0),
    });
    let stage = EmoteStage::new(host.clone(), None).unwrap();
    (stage, host, waking)
}

fn emote(id: u64, name: &str, side: u32) -> Emote {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, side, side);
    encoder.set_color(png::ColorType::Rgba);
    let pixels = [255, 0, 0, 255].repeat((side * side) as usize);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
    Emote {
        id,
        name: name.to_owned(),
        images: vec![EmoteImage {
            data,
            width: side,
            height: side,
            ..EmoteImage::default()
        }],
        ..Emote::default()
    }
}

fn modifier(id: u64, name: &str, css: &str) -> Modifier {
    Modifier {
        id,
        name: name.to_owned(),
        style_sheet: Some(StyleSheet {
            css: css.to_owned(),
            ..StyleSheet::default()
        }),
        ..Modifier::default()
    }
}

fn bundle(emotes: Vec<Emote>, modifiers: Vec<Modifier>) -> Vec<u8> {
    let bundle = AssetBundle {
        is_delta: true,
        emotes,
        modifiers,
        ..AssetBundle::default()
    };
    bundle.encode_to_vec()
}

fn show(stage: &EmoteStage, room: u64, name: &str, modifiers: &[&str]) -> EmoteLine {
    let piece = EmotePiece::Emote {
        name: name.to_owned(),
        modifiers: modifiers.iter().map(|&m| m.to_owned()).collect(),
    };
    let author = EmotePiece::Element {
        classes: vec!["chat__message__author".to_owned()],
    };
    stage.show(0, room, vec![author, piece], SHOW)
}

/// The first frame with nothing missing, and all the textures up to it.
fn settle(stage: &EmoteStage, views: &[u64], waking: &Receiver<()>) -> EmoteFrames {
    let mut textures = Vec::new();
    loop {
        let mut frames = stage.frame(0, 2.0, views.to_vec());
        textures.append(&mut frames.textures);
        if !frames.late {
            return EmoteFrames { textures, ..frames };
        }
        waking.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}

#[test]
fn a_texture_is_given_once_and_named_once_it_is_gone() {
    let (stage, _, waking) = stage();
    let room = stage.open_room();
    // The drawing thread keeps the emotes' own pictures, but not those it makes of them.
    let blur = modifier(2, "blur", ".this { filter: blur(2px) }");
    stage.apply(room, bundle(vec![emote(1, "a", 20)], vec![blur]));
    let line = show(&stage, room, "a", &["blur"]);
    assert_eq!(line.views.len(), 2);
    assert_eq!(line.views[0], None);
    let view = line.views[1].unwrap();

    let first = settle(&stage, &[view], &waking);
    let [texture] = first.textures[..] else {
        panic!("{first:?}")
    };
    assert_ne!(texture.address, 0);
    let layer = &first.frames[0].layers[0];
    assert_eq!((first.frames[0].view, layer.texture), (view, texture.id));
    // Evenly around the emote, past its margin, at two px to a dp.
    let middle = layer.e + layer.a * texture.width as f32 / 2.0;
    assert_eq!(middle, 26.0);

    let again = stage.frame(1, 2.0, vec![view]);
    assert!(again.textures.is_empty() && again.freed.is_empty());
    assert_eq!(again.frames[0].layers[0].texture, texture.id);
    assert_eq!(again.next, None);

    stage.close_room(room);
    let gone = stage.frame(2, 2.0, vec![view]);
    assert!(gone.frames.is_empty());
    assert_eq!(gone.freed, [texture.id]);
}

#[test]
fn an_emote_takes_up_what_its_rooms_bundles_say() {
    let (stage, _, _waking) = stage();
    let room = stage.open_room();
    let view = show(&stage, room, "a", &["wide"]).views[1].unwrap();
    assert_eq!(stage.size(view), None);
    let wide = modifier(2, "wide", ".this { width: 90px }");
    assert!(stage.apply(room, bundle(vec![emote(1, "a", 20)], vec![])));
    let size = |width, height| Some(EmoteSize { width, height });
    assert_eq!(stage.size(view), size(26.0, 20.0));
    assert!(stage.apply(room, bundle(vec![], vec![wide.clone()])));
    assert_eq!(stage.size(view), size(96.0, 20.0));
    assert!(!stage.apply(room, bundle(vec![], vec![wide])));
    assert!(!stage.apply(room, vec![0xff; 9]));
    let names = ["a", "b"].map(str::to_owned).to_vec();
    assert_eq!(stage.sizes(room, names), [size(26.0, 20.0), None]);
    assert_eq!(stage.size(view), size(96.0, 20.0));
}

#[test]
fn an_animation_says_when_it_goes_on_unless_motion_is_off() {
    let (stage, _, waking) = stage();
    let room = stage.open_room();
    let spin = "@keyframes spin { 100% { transform: rotate(360deg) } } .this { animation: spin 1s linear infinite }";
    stage.apply(
        room,
        bundle(vec![emote(1, "a", 20)], vec![modifier(2, "spin", spin)]),
    );
    let view = show(&stage, room, "a", &["spin"]).views[1].unwrap();
    let first = settle(&stage, &[view], &waking);
    assert!(first.next.is_some(), "{first:?}");
    let turned = stage.frame(250_000_000, 2.0, vec![view]);
    let layer = &turned.frames[0].layers[0];
    assert!(layer.a.abs() < 1e-3 && layer.b > 0.0, "{layer:?}");

    let pieces = vec![EmotePiece::Emote {
        name: "a".to_owned(),
        modifiers: vec!["spin".to_owned()],
    }];
    let still = EmoteShow {
        motion: false,
        ..SHOW
    };
    let view = stage.show(0, room, pieces, still).views[0].unwrap();
    assert_eq!(settle(&stage, &[view], &waking).next, None);
}

#[test]
fn the_app_draws_an_emoji_once() {
    let (stage, host, waking) = stage();
    let room = stage.open_room();
    let css = r#".this::after { content: "\1F600"; position: absolute; top: 0; left: 0; font-size: 12px; line-height: 12px }"#;
    stage.apply(
        room,
        bundle(vec![emote(1, "a", 20)], vec![modifier(2, "smile", css)]),
    );
    let view = show(&stage, room, "a", &["smile"]).views[1].unwrap();
    let frames = settle(&stage, &[view], &waking);
    assert_eq!(frames.frames[0].layers.len(), 2);
    stage.frame(1, 3.0, vec![view]);
    assert_eq!(host.glyphs.load(Ordering::Relaxed), 1);
}
