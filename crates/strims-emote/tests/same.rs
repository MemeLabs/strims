// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Style sheets that say the same thing in two ways, in the manner of the web
//! platform tests' reference tests. hack/emote-compare/compare.py --cases
//! holds Chromium to them too.

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use strims_base::time::Duration;
use strims_emote::{
    Emote, Image, Modifier, ModifierSource, NoGlyphs, Options, Source, Textures, flatten,
};

/// Properties no case can show without text, which hosts draw.
const TEXT: [&str; 3] = ["color", "font-size", "line-height"];

fn image(png: &[u8]) -> Image {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    Image::from_rgba(info.width, info.height, data).unwrap()
}

static EMOTE: LazyLock<Image> = LazyLock::new(|| image(include_bytes!("data/same/emote.png")));
static ASSET: LazyLock<Image> = LazyLock::new(|| image(include_bytes!("data/same/a.png")));

/// The emote under `css`, with 60 CSS px of room around its layout's corner.
fn draw(css: &str, scale: f32) -> Vec<u8> {
    let assets = [("a.png".to_owned(), ASSET.clone())].into();
    let modifier = Modifier::parse(ModifierSource {
        name: "case",
        css,
        assets: &assets,
        priority: 0,
        extra_wraps: 0,
        order: 0,
    })
    .unwrap_or_else(|e| panic!("{e}: {css}"));
    assert!(
        modifier.unsupported().is_empty(),
        "{:?}: {css}",
        modifier.unsupported()
    );
    let source = Source {
        name: "a",
        images: vec![(EMOTE.clone(), 1.0)],
        sprite: None,
    };
    let mut emote = Emote::new(source, &[Arc::new(modifier)], Options::default()).unwrap();
    let layers = emote.layers(Duration::ZERO, scale, &mut Textures::new(), &mut NoGlyphs);
    let (room, side) = (-60.0 * scale, (180.0 * scale) as u32);
    flatten(&layers, room, room, side, side)
        .unwrap()
        .data()
        .to_vec()
}

/// The mean difference over the pixels either paints, and the greatest.
fn apart(a: &[u8], b: &[u8]) -> (f64, u8) {
    let (mut sum, mut painted, mut most) = (0.0, 0.0f64, 0);
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        if p[3] == 0 && q[3] == 0 {
            continue;
        }
        painted += 1.0;
        for (p, q) in p.iter().zip(q) {
            sum += f64::from(p.abs_diff(*q)) / 4.0;
            most = most.max(p.abs_diff(*q));
        }
    }
    (sum / painted.max(1.0), most)
}

#[test]
fn two_ways_to_say_a_thing_draw_the_same() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("data/same.json")).unwrap();
    let mut wrong = Vec::new();
    let mut read = BTreeSet::new();
    for case in &cases {
        let css = |k: &str| case[k].as_str().unwrap();
        for scale in [1.0, 3.0] {
            let (a, b) = (draw(css("a"), scale), draw(css("b"), scale));
            let (mean, most) = apart(&a, &b);
            // An image cut by a clip isn't blended with the pixels beyond it,
            // one by a mask is.
            if mean > 0.75 {
                wrong.push(format!(
                    "{} at {scale}x: {mean:.2}, {most} at most",
                    case["name"]
                ));
            }
            if apart(&a, &draw("", scale)).0 < 1.0 {
                wrong.push(format!("{} at {scale}x: does nothing", case["name"]));
            }
        }
        for block in [css("a"), css("b")] {
            for decl in block.split(['{', '}', ';']) {
                if let Some((name, _)) = decl.split_once(':') {
                    read.insert(name.trim().to_owned());
                }
            }
        }
    }
    for name in strims_emote::PROPERTIES {
        if !read.contains(*name) && !TEXT.contains(name) {
            wrong.push(format!("no case has {name}"));
        }
    }
    assert!(wrong.is_empty(), "{} of\n{}", wrong.len(), wrong.join("\n"));
}
