// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reads the rooms' GIFs and SVGs, which anyone may have made.

use std::panic::{AssertUnwindSafe, catch_unwind};

use gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit, Repeat};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, ImageHrefResolver, Options, Resolvers, Tree};
use strims_base::time::Duration;
use strims_emote::{Decoder, Image, MAX_FRAMES, MAX_PNG_BYTES};

use crate::svg_cost;

/// The largest SVG read, in bytes: what it can ask for grows with its size.
const MAX_SVG_BYTES: usize = 256 << 10;
/// How deep an SVG's elements go, by what they use too: they're read and drawn
/// recursively.
const MAX_SVG_DEPTH: u32 = 64;
/// The most pixels along an SVG's side.
const MAX_SVG_SIDE: u32 = 2048;
/// The most an SVG may take to draw, in about pixels painted: a full picture's
/// 64 times over at its largest.
const MAX_SVG_COST: f32 = 268_435_456.0;
/// How long a GIF's frame shows if it says less than two hundredths of a
/// second, as in browsers.
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

/// A [`Decoder`] of GIFs and of SVGs. SVGs' text and linked files don't show.
#[derive(Default)]
pub struct Decoders;

impl Decoder for Decoders {
    fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image> {
        // The libraries aren't trusted never to panic on a hostile file.
        let read = catch_unwind(AssertUnwindSafe(|| match file.starts_with(b"GIF8") {
            true => read_gif(file, width, height),
            false => read_svg(file, width, height),
        }));
        read.unwrap_or_else(|_| {
            tracing::warn!(bytes = file.len(), "an emote's image broke its reader");
            None
        })
    }
}

fn read_gif(file: &[u8], width: u32, height: u32) -> Option<Image> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.set_memory_limit(MemoryLimit::Bytes(MAX_PNG_BYTES.try_into().ok()?));
    let mut reader = options.read_info(file).ok()?;
    if (u32::from(reader.width()), u32::from(reader.height())) != (width, height) {
        return None;
    }
    let (w, h) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let mut canvas = vec![0u8; w * h * 4];
    let mut frames: Vec<(Image, Duration)> = Vec::new();
    let (mut read, mut pixels) = (0, Vec::new());
    // A file cut short shows what there is of it.
    while let Ok(Some(frame)) = reader.next_frame_info() {
        let frame = frame.clone();
        // A frame may be larger than the picture, and is read whole.
        read += u64::from(frame.width) * u64::from(frame.height) * 4;
        let count = frames.len() as u64 + 1;
        if count > u64::from(MAX_FRAMES) || read.max(count * canvas.len() as u64) > MAX_PNG_BYTES {
            return None;
        }
        pixels.resize(reader.buffer_size(), 0);
        if reader.read_into_buffer(&mut pixels).is_err() {
            break;
        }
        let under = (frame.dispose == DisposalMethod::Previous).then(|| canvas.clone());
        let (left, top) = (usize::from(frame.left), usize::from(frame.top));
        let row = usize::from(frame.width) * 4;
        let shown = row.min(w.saturating_sub(left) * 4);
        // The rows of it that are in the picture.
        let rows = |canvas: &mut [u8], each: &mut dyn FnMut(&mut [u8], usize)| {
            let rows = canvas.chunks_exact_mut(w * 4).skip(top);
            for (y, line) in rows.take(usize::from(frame.height)).enumerate() {
                if let Some(line) = line.get_mut(left * 4..left * 4 + shown) {
                    each(line, y);
                }
            }
        };
        rows(&mut canvas, &mut |line, y| {
            let source = pixels.get(y * row..y * row + shown);
            let source = source.unwrap_or_default().as_chunks::<4>().0;
            for (under, over) in line.as_chunks_mut::<4>().0.iter_mut().zip(source) {
                if over[3] != 0 {
                    *under = *over;
                }
            }
        });
        let shows = match frame.delay {
            0 | 1 => DEFAULT_DELAY,
            hundredths => Duration::from_millis(i64::from(hundredths) * 10),
        };
        frames.push((Image::from_rgba(width, height, canvas.clone()).ok()?, shows));
        match (frame.dispose, under) {
            (DisposalMethod::Previous, Some(under)) => canvas = under,
            (DisposalMethod::Background, _) => rows(&mut canvas, &mut |line, _| line.fill(0)),
            _ => {}
        }
    }
    let turns = match reader.repeat() {
        Repeat::Infinite => None,
        Repeat::Finite(again) => Some(u32::from(again) + 1),
    };
    Image::animated(&frames, turns).ok()
}

fn read_svg(file: &[u8], width: u32, height: u32) -> Option<Image> {
    if file.len() > MAX_SVG_BYTES || width.max(height) > MAX_SVG_SIDE {
        return None;
    }
    let text = std::str::from_utf8(file).ok()?;
    let options = Options {
        max_depth: MAX_SVG_DEPTH,
        ..Options::default()
    };
    let resolvers = Resolvers {
        image_href: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = Tree::from_str(text, &options, &resolvers).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    let size: usvg::Size = tree.size();
    let (x, y) = (width as f32 / size.width(), height as f32 / size.height());
    let scale = Transform::from_scale(x, y);
    if !svg_cost::is_within(tree.root(), scale, (width, height), MAX_SVG_COST) {
        return None;
    }
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Image::from_premultiplied(width, height, pixmap.take()).ok()
}

#[cfg(test)]
#[path = "decoders_test.rs"]
mod tests;
