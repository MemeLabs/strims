// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the emotes' renderer takes from its host: the kinds of images it
//! doesn't read, and the desktop's emoji.

use std::collections::BTreeMap;

use gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit, Repeat};
use gtk::{cairo, pango};
use pangocairo::functions as text;
use pangocairo::prelude::*;
use strims_base::time::Duration;
use strims_emote::{Decoder, Glyph, Glyphs, Image, LineMetrics, MAX_FRAMES, MAX_PNG_BYTES};

use crate::ui::images;

/// Emotes' GIFs and SVGs. It runs on the renderer's thread.
pub struct Files;

impl Decoder for Files {
    fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image> {
        if file.starts_with(b"GIF8") {
            return gif(file, width, height);
        }
        let (width, height, pixels) = images::rgba(file, width, height)?;
        Image::from_rgba(width, height, pixels).ok()
    }
}

fn gif(file: &[u8], width: u32, height: u32) -> Option<Image> {
    let side = |v: u32| usize::try_from(v).ok();
    let (w, h) = (side(width)?, side(height)?);
    let size = w.checked_mul(h)?.checked_mul(4)?;
    let most = usize::try_from(MAX_PNG_BYTES).ok()?;
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.set_memory_limit(MemoryLimit::Bytes(MAX_PNG_BYTES.try_into().ok()?));
    let mut decoder = options.read_info(file).ok()?;
    if (u32::from(decoder.width()), u32::from(decoder.height())) != (width, height) {
        return None;
    }
    let mut canvas = vec![0; size];
    let mut frames = Vec::new();
    // One cut short shows the frames it has.
    while let Ok(Some(frame)) = decoder.read_next_frame() {
        // Nor does a long one show more than there's room for.
        if frames.len() >= MAX_FRAMES as usize || (frames.len() + 1) * size > most {
            break;
        }
        let before = (frame.dispose == DisposalMethod::Previous).then(|| canvas.clone());
        let (left, top) = (usize::from(frame.left), usize::from(frame.top));
        let columns = usize::from(frame.width).min(w.saturating_sub(left));
        let rows = usize::from(frame.height).min(h.saturating_sub(top));
        let row = |y: usize| ((top + y) * w + left) * 4..((top + y) * w + left + columns) * 4;
        for y in 0..rows {
            let from = y * usize::from(frame.width) * 4;
            let from = frame.buffer.get(from..from + columns * 4)?;
            let onto = canvas.get_mut(row(y))?;
            let (onto, from) = (onto.as_chunks_mut::<4>().0, from.as_chunks::<4>().0);
            for (onto, from) in onto.iter_mut().zip(from) {
                if from[3] != 0 {
                    *onto = *from;
                }
            }
        }
        // As browsers do with the shortest ones.
        let shows = if frame.delay < 2 { 10 } else { frame.delay };
        let image = Image::from_rgba(width, height, canvas.clone()).ok()?;
        frames.push((image, Duration::from_millis(i64::from(shows) * 10)));
        match (frame.dispose, before) {
            (_, Some(before)) => canvas = before,
            (DisposalMethod::Background, None) => {
                for y in 0..rows {
                    canvas.get_mut(row(y))?.fill(0);
                }
            }
            _ => {}
        }
    }
    let turns = match decoder.repeat() {
        Repeat::Infinite => None,
        Repeat::Finite(again) => Some(u32::from(again) + 1),
    };
    Image::animated(&frames, turns).ok()
}

/// The most texts kept, the most bytes of their pictures, and the largest size
/// they're drawn at.
const MAX_TEXTS: usize = 256;
const MAX_TEXT_BYTES: usize = 16 << 20;
const MAX_SIZE: f32 = 256.0;
/// Pixels drawn to one of a text's, unless they'd be more than `MAX_PIXELS`.
const FINE: f32 = 2.0;
const MAX_PIXELS: f32 = 1_048_576.0;

/// The desktop's fonts.
#[derive(Default)]
pub struct Emoji {
    drawn: BTreeMap<(String, u32), Option<Glyph>>,
    /// Of the pictures in `drawn`.
    bytes: usize,
    lines: BTreeMap<u32, LineMetrics>,
}

fn layout(text: &str, size: f32) -> pango::Layout {
    let layout = pango::Layout::new(&pangocairo::FontMap::default().create_context());
    let mut font = pango::FontDescription::from_string("sans-serif");
    font.set_absolute_size(f64::from(size) * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    layout.set_text(text);
    layout
}

#[allow(clippy::cast_possible_truncation)]
fn px(units: i32) -> f32 {
    (f64::from(units) / f64::from(pango::SCALE)) as f32
}

fn draw(string: &str, size: f32) -> Option<Glyph> {
    let layout = layout(string, size * FINE);
    let (ink, logical) = layout.extents();
    let baseline = px(layout.baseline());
    let (left, top) = (px(ink.x()).floor(), px(ink.y()).floor());
    let width = px(ink.x() + ink.width()).ceil() - left;
    let height = px(ink.y() + ink.height()).ceil() - top;
    if !(1.0..=4096.0).contains(&width) || !(1.0..=4096.0).contains(&height) {
        return None;
    }
    let less = (MAX_PIXELS / (width * height)).sqrt().min(1.0);
    #[allow(clippy::cast_possible_truncation)]
    let (w, h) = ((width * less).ceil() as i32, (height * less).ceil() as i32);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(
            f64::from(w) / f64::from(width),
            f64::from(h) / f64::from(height),
        );
        cr.translate(f64::from(-left), f64::from(-top));
        text::show_layout(&cr, &layout);
    }
    surface.flush();
    let stride = usize::try_from(surface.stride()).ok()?;
    let row = usize::try_from(w).ok()? * 4;
    let data = surface.data().ok()?;
    let mut pixels = Vec::with_capacity(row * usize::try_from(h).ok()?);
    for line in data.chunks_exact(stride) {
        for pixel in line.get(..row)?.as_chunks::<4>().0 {
            let [a, r, g, b] = u32::from_ne_bytes(*pixel).to_be_bytes();
            pixels.extend([r, g, b, a]);
        }
    }
    let image = Image::from_premultiplied(w.unsigned_abs(), h.unsigned_abs(), pixels).ok()?;
    Some(Glyph {
        image,
        left: left / FINE,
        top: (baseline - top) / FINE,
        width: width / FINE,
        height: height / FINE,
        advance: px(logical.width()) / FINE,
    })
}

/// The size a text is drawn at to show at `size`: one of few, so that a text
/// that grows isn't drawn for every frame.
fn drawn_size(size: f32) -> f32 {
    let step = (size / 32.0).max(1.0).log2().floor().exp2();
    (size / step).ceil() * step
}

fn bytes(glyph: Option<&Glyph>) -> usize {
    glyph.map_or(0, |g| (g.image.width() * g.image.height() * 4) as usize)
}

impl Glyphs for Emoji {
    fn text(&mut self, text: &str, size: f32) -> Option<Glyph> {
        if !(1.0..=MAX_SIZE).contains(&size) {
            return None;
        }
        let at = drawn_size(size);
        let key = (text.to_owned(), at.to_bits());
        let drawn = if let Some(drawn) = self.drawn.get(&key) {
            drawn.clone()
        } else {
            let drawn = draw(text, at);
            let more = bytes(drawn.as_ref());
            if self.drawn.len() >= MAX_TEXTS || self.bytes + more > MAX_TEXT_BYTES {
                self.drawn.clear();
                self.bytes = 0;
            }
            self.bytes += more;
            self.drawn.insert(key, drawn.clone());
            drawn
        };
        let less = size / at;
        drawn.map(|g| Glyph {
            image: g.image,
            left: g.left * less,
            top: g.top * less,
            width: g.width * less,
            height: g.height * less,
            advance: g.advance * less,
        })
    }

    fn line(&mut self, size: f32) -> LineMetrics {
        if self.lines.len() >= MAX_TEXTS {
            self.lines.clear();
        }
        *self.lines.entry(size.to_bits()).or_insert_with(|| {
            let metrics = layout("", size.clamp(0.0, MAX_SIZE)).context();
            let font = layout("", size.clamp(0.0, MAX_SIZE)).font_description();
            let metrics = metrics.metrics(font.as_ref(), None);
            LineMetrics {
                ascent: px(metrics.ascent()).round(),
                descent: px(metrics.descent()).round(),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use gif::{Encoder, Frame};

    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const NONE: [u8; 4] = [0; 4];

    /// A 2 by 1 GIF: red, then blue on its right half.
    fn blinks(dispose: DisposalMethod) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, 2, 1, &[]).unwrap();
        encoder.set_repeat(Repeat::Infinite).unwrap();
        let mut red = Frame::from_rgba_speed(2, 1, &mut [RED, RED].concat(), 1);
        red.delay = 7;
        red.dispose = dispose;
        encoder.write_frame(&red).unwrap();
        let mut blue = Frame::from_rgba_speed(1, 1, &mut BLUE.to_vec(), 1);
        blue.left = 1;
        encoder.write_frame(&blue).unwrap();
        drop(encoder);
        out
    }

    /// The pixels of each frame of a file, by the times it changes.
    fn film(file: Vec<u8>, width: u32, height: u32) -> Vec<(i64, Vec<u8>)> {
        use strims_emote::{Emote, Neighbors, NoGlyphs, Options, Source, Textures};
        let image = Image::later(file, width, height).unwrap();
        let source = Source {
            name: "e",
            images: vec![(image, 1.0)],
            sprite: None,
        };
        let options = Options {
            animate_forever: false,
            hover: false,
            still: false,
            redraw_interval: Duration::ZERO,
        };
        let none = Neighbors {
            before: strims_emote::Beside::Nothing,
            after: strims_emote::Beside::Nothing,
        };
        let mut emote = Emote::new(source, &[], options, none).unwrap();
        let mut textures = Textures::with_decoder(Box::new(Files));
        let at = emote.layout().picture;
        let (mut time, mut out) = (Duration::ZERO, Vec::new());
        for _ in 0..3 {
            let layers = emote.layers(time, 1.0, &mut textures, &mut NoGlyphs);
            let seen = strims_emote::flatten(&layers, at.x, at.y, width, height).unwrap();
            out.push((time.as_millis(), seen.data().to_vec()));
            match emote.next_change(time) {
                Some(next) if next > time => time = next,
                _ => break,
            }
        }
        out
    }

    #[test]
    fn a_gif_plays_at_its_own_pace() {
        let both = [RED, BLUE].concat();
        let red = [RED, RED].concat();
        assert_eq!(
            film(blinks(DisposalMethod::Keep), 2, 1),
            [(0, red.clone()), (70, both), (170, red.clone())]
        );
        let cleared = [NONE, BLUE].concat();
        let film = film(blinks(DisposalMethod::Background), 2, 1);
        assert_eq!(film.get(1), Some(&(70, cleared)));
    }

    #[test]
    fn a_gif_that_lies_or_is_damaged_doesnt_show() {
        let file = blinks(DisposalMethod::Keep);
        assert!(gif(&file, 3, 1).is_none(), "another size");
        assert!(gif(file.get(..12).unwrap(), 2, 1).is_none());
        assert!(gif(b"GIF89a", 2, 1).is_none());
        for cut in 0..file.len() {
            gif(file.get(..cut).unwrap(), 2, 1);
        }
    }

    #[test]
    fn a_long_gif_shows_the_frames_there_is_room_for() {
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, 1, 1, &[]).unwrap();
        for _ in 0..MAX_FRAMES + 5 {
            let red = Frame::from_rgba_speed(1, 1, &mut RED.to_vec(), 30);
            encoder.write_frame(&red).unwrap();
        }
        drop(encoder);
        assert!(gif(&file, 1, 1).is_some());
    }

    #[test]
    fn a_text_that_grows_is_drawn_few_times() {
        let mut emoji = Emoji::default();
        let mut before = 0.0;
        for step in 0..300_u16 {
            let size = 200.0 + f32::from(step) / 6.0;
            let glyph = emoji.text("WWWWWWWW", size).unwrap();
            // Fonts round their letters' widths.
            assert!(glyph.advance > before * 0.995, "it grows evenly");
            before = glyph.advance;
            assert!(emoji.bytes <= MAX_TEXT_BYTES);
            assert!(bytes(Some(&glyph)) <= 5 << 20);
        }
        assert!(emoji.drawn.len() <= 16, "{}", emoji.drawn.len());
        for n in 0..40 {
            emoji.text(&format!("WWWWWWW{n}"), 250.0).unwrap();
            assert!(emoji.bytes <= MAX_TEXT_BYTES);
        }
        assert!(emoji.text("W", 257.0).is_none());
    }

    #[test]
    fn svgs_are_drawn_at_the_size_their_room_says() {
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 1'>\
            <rect width='1' height='1' fill='red'/></svg>";
        let image = Files.decode(svg, 6, 4).unwrap();
        assert_eq!((image.width(), image.height()), (6, 4));
        assert!(Files.decode(b"nothing", 6, 4).is_none());
    }
}
