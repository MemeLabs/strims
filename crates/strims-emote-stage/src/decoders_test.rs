// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use gif::{Encoder, Frame};
use proptest::prelude::*;
use strims_emote::{Emote, Neighbors, NoGlyphs, Options as Look, Painter, Source, Textures};

use super::*;

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// A frame of one colour: where it is, its delay, and what goes before the next.
fn frame(
    at: (u16, u16, u16, u16),
    color: u8,
    delay: u16,
    dispose: DisposalMethod,
) -> Frame<'static> {
    let (left, top, width, height) = at;
    Frame {
        left,
        top,
        width,
        height,
        delay,
        dispose,
        buffer: vec![color; usize::from(width) * usize::from(height)].into(),
        ..Frame::default()
    }
}

fn gif(side: u16, repeat: Option<Repeat>, frames: &[Frame<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, side, side, &[RED, BLUE].concat()).unwrap();
    if let Some(repeat) = repeat {
        encoder.set_repeat(repeat).unwrap();
    }
    frames.iter().for_each(|f| encoder.write_frame(f).unwrap());
    drop(encoder);
    out
}

/// The pixels of a picture `side` wide, `at` ms after it appears.
fn pixels(file: &[u8], side: u32, at: i64) -> Vec<[u8; 4]> {
    let image = Image::later(file.to_vec(), side, side).unwrap();
    let source = Source {
        name: "a",
        images: vec![(image, 1.0)],
        sprite: None,
    };
    let emote = Emote::new(source, &[], Look::default(), Neighbors::default()).unwrap();
    let mut pictures = strims_emote::Pictures::new(1 << 20);
    let mut spots = strims_emote::Spots::default();
    let mut painter = Painter::new(Textures::with_decoder(Box::new(Decoders)));
    let mut layers = Vec::new();
    // Its frames are known once its file has been read.
    for _ in 0..3 {
        let jobs;
        let time = Duration::from_millis(at);
        (layers, jobs) = emote.place(time, 1.0, &mut pictures, &mut spots, &mut NoGlyphs);
        for job in jobs {
            let drawn = painter.draw(job);
            spots.show(drawn.job().spot(), &drawn);
            pictures.keep(&drawn);
        }
    }
    // Past its margin.
    let shot = strims_emote::flatten(&layers, 3.0, 0.0, side, side).unwrap();
    shot.data().as_chunks::<4>().0.to_vec()
}

const NONE: [u8; 4] = [0; 4];
const R: [u8; 4] = [255, 0, 0, 255];
const B: [u8; 4] = [0, 0, 255, 255];

#[test]
fn a_gifs_frames_go_over_those_before_them() {
    use DisposalMethod::{Background, Keep, Previous};
    let file = gif(
        2,
        Some(Repeat::Infinite),
        &[
            frame((0, 0, 2, 2), 0, 10, Keep),
            frame((1, 0, 1, 1), 1, 10, Previous),
            frame((0, 1, 1, 1), 1, 10, Background),
            frame((1, 1, 1, 1), 1, 10, Keep),
        ],
    );
    assert_eq!(pixels(&file, 2, 0), [R, R, R, R]);
    assert_eq!(pixels(&file, 2, 150), [R, B, R, R]);
    assert_eq!(pixels(&file, 2, 250), [R, R, B, R]);
    assert_eq!(pixels(&file, 2, 350), [R, R, NONE, B]);
    assert_eq!(pixels(&file, 2, 400), [R, R, R, R]);
}

#[test]
fn a_gif_plays_as_often_as_it_says_and_no_faster_than_browsers_do() {
    let keep = DisposalMethod::Keep;
    let frames = [
        frame((0, 0, 1, 1), 0, 1, keep),
        frame((0, 0, 1, 1), 1, 5, keep),
    ];
    let once = gif(1, None, &frames);
    assert_eq!(pixels(&once, 1, 99), [R]);
    assert_eq!(pixels(&once, 1, 101), [B]);
    assert_eq!(pixels(&once, 1, 160), [B]);
    let twice = gif(1, Some(Repeat::Finite(1)), &frames);
    assert_eq!(pixels(&twice, 1, 160), [R]);
    assert_eq!(pixels(&twice, 1, 310), [B]);
}

#[test]
fn a_gif_of_another_size_or_too_many_pixels_is_refused() {
    let red = frame((0, 0, 2, 2), 0, 10, DisposalMethod::Keep);
    let file = gif(2, None, std::slice::from_ref(&red));
    assert!(Decoders.decode(&file, 2, 2).is_some());
    assert!(Decoders.decode(&file, 2, 3).is_none());
    // Each is a frame of the whole picture, however little of it it draws.
    let many = gif(1024, None, &vec![red; 9]);
    assert!(Decoders.decode(&many, 1024, 1024).is_none());
}

#[test]
fn an_svg_fills_the_size_its_room_gives() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><path fill="#f00" d="M0 0h1v2H0z"/></svg>"##;
    assert_eq!(pixels(svg.as_bytes(), 2, 0), [R, NONE, R, NONE]);
    assert_eq!(pixels(svg.as_bytes(), 4, 0)[..4], [R, R, NONE, NONE]);
}

#[test]
fn an_svg_reads_no_other_files() {
    let dir = env!("CARGO_MANIFEST_DIR");
    let other = format!("{dir}/../strims-emote/tests/data/same/a.png");
    assert!(std::fs::exists(&other).unwrap());
    let inside = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2'><path d='M0 0h2v2H0z'/></svg>";
    for link in [other.as_str(), inside] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image href="{link}" width="2" height="2"/></svg>"#
        );
        assert_eq!(pixels(svg.as_bytes(), 2, 0), [NONE; 4]);
    }
}

#[test]
fn an_svg_made_to_break_its_reader_is_refused() {
    let svg = |inside: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="8">{inside}</svg>"#
        )
    };
    let decode = |svg: String| Decoders.decode(svg.as_bytes(), 8, 8).is_some();
    let deep = |n: usize| {
        svg(&format!(
            "{}{}",
            "<g opacity='.9'>".repeat(n),
            "</g>".repeat(n)
        ))
    };
    assert!(decode(deep(32)));
    assert!(!decode(deep(MAX_SVG_DEPTH as usize + 1)));
    assert!(!decode(deep(10_000)));
    // Each inside the one before, by reference alone.
    let chain: String = (1..4_000)
        .map(|i| {
            format!(
                r##"<g id="a{i}" opacity=".9"><use xlink:href="#a{}"/></g>"##,
                i + 1
            )
        })
        .collect();
    assert!(!decode(svg(&chain)));
    assert!(
        Decoders
            .decode(svg(&" ".repeat(MAX_SVG_BYTES)).as_bytes(), 8, 8)
            .is_none()
    );
    assert!(
        Decoders
            .decode(svg("").as_bytes(), MAX_SVG_SIDE + 1, 8)
            .is_none()
    );
    // Each of them twice the one before.
    let doubled: String = (1..60)
        .map(|i| {
            format!(
                r##"<g id="a{i}"><use xlink:href="#a{p}"/><use xlink:href="#a{p}"/></g>"##,
                p = i - 1
            )
        })
        .collect();
    let doubled = svg(&format!(r#"<path id="a0" d="M0 0h1v1z"/>{doubled}"#));
    let _ = Decoders.decode(doubled.as_bytes(), 8, 8);
}

proptest! {
    #[test]
    fn damaged_files_are_read_or_refused(cut in 0usize..400, at in 0usize..400, to: u8, svg: bool) {
        let mut file = match svg {
            true => br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><filter id="f"><feTurbulence baseFrequency="2" numOctaves="3"/></filter><g filter="url(#f)"><path d="M0 0h4v4z"/></g></svg>"##.to_vec(),
            false => gif(4, Some(Repeat::Finite(2)), &vec![frame((1, 1, 3, 3), 1, 4, DisposalMethod::Previous); 5]),
        };
        file.truncate(cut.max(8));
        if let Some(byte) = file.get_mut(at) {
            *byte = to;
        }
        if let Some(image) = Decoders.decode(&file, 4, 4) {
            prop_assert_eq!((image.width(), image.height()), (4, 4));
        }
    }
}
