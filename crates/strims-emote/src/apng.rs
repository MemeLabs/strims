// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! PNG files read into whole frames.

use std::io::Cursor;

use png::{BlendOp, ColorType, DecodingError, DisposeOp, Transformations};

use crate::anim::Ms;
use crate::image::{MAX_FRAMES, MAX_IMAGE_SIDE, MAX_PNG_BYTES, PngError, Texture};

impl From<DecodingError> for PngError {
    fn from(e: DecodingError) -> PngError {
        match e {
            DecodingError::LimitsExceeded => PngError::TooLarge,
            _ => PngError::Damaged,
        }
    }
}

/// A file's frames with how long each shows, and how many times they play,
/// none for no end.
pub type Frames = (Vec<(Texture, Ms)>, Option<u32>);

/// The width and height a file gives itself.
pub fn size_of(file: &[u8]) -> Result<(u32, u32), PngError> {
    header(&mut png::Decoder::new(Cursor::new(file)))
}

fn header(decoder: &mut png::Decoder<Cursor<&[u8]>>) -> Result<(u32, u32), PngError> {
    let info = decoder.read_header_info()?;
    let (width, height) = (info.width, info.height);
    if width.max(height) > MAX_IMAGE_SIDE || size(width, height) > MAX_PNG_BYTES {
        return Err(PngError::TooLarge);
    }
    Ok((width, height))
}

pub fn read(file: &[u8]) -> Result<Frames, PngError> {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let (width, height) = header(&mut decoder)?;
    let mut reader = decoder.read_info()?;
    // png panics on a palette with part of a colour, or more than there can be.
    if let Some(palette) = &reader.info().palette
        && (palette.len() % 3 != 0 || palette.len() > 3 * 256)
    {
        return Err(PngError::Damaged);
    }
    let animation = reader.info().animation_control;
    let count = animation.map_or(1, |a| a.num_frames).max(1);
    if count > MAX_FRAMES || size(width, height) * u64::from(count) > MAX_PNG_BYTES {
        return Err(PngError::TooLarge);
    }
    let mut buffer = vec![0; reader.output_buffer_size().ok_or(PngError::TooLarge)?];
    let turns = animation.map(|a| a.num_plays).filter(|n| *n > 0);

    // The picture may stand in for the animation where that isn't shown.
    let apart =
        animation.is_some_and(|a| a.num_frames > 0) && reader.info().frame_control.is_none();
    if apart {
        reader.next_frame(&mut buffer)?;
    }
    let mut canvas = Canvas {
        width: width as usize,
        data: vec![0; size(width, height) as usize],
    };
    let mut frames = Vec::new();
    for _ in 0..count {
        let info = reader.next_frame(&mut buffer)?;
        let control = reader.info().frame_control.filter(|_| animation.is_some());
        let stride = match reader.info().interlaced {
            // Laid out as if the frame were as wide as the picture.
            true => reader.output_line_size(width).ok_or(PngError::TooLarge)?,
            false => info.line_size,
        };
        let pixels = buffer
            .chunks(stride.max(1))
            .take(info.height as usize)
            .map(|row| premultiplied(row, info.color_type).take(info.width as usize));
        let Some(control) = control else {
            canvas.draw(0, 0, BlendOp::Source, pixels);
            frames.push((Texture::new(width, height, canvas.data.clone()), 0.0));
            break;
        };
        let (x, y) = (control.x_offset as usize, control.y_offset as usize);
        let before = (control.dispose_op == DisposeOp::Previous).then(|| canvas.data.clone());
        canvas.draw(x, y, control.blend_op, pixels);
        frames.push((
            Texture::new(width, height, canvas.data.clone()),
            delay(control.delay_num, control.delay_den),
        ));
        match (control.dispose_op, before) {
            (DisposeOp::Previous, Some(before)) => canvas.data = before,
            (DisposeOp::Background, _) => {
                let clear = (0..info.height).map(|_| (0..info.width).map(|_| [0; 4]));
                canvas.draw(x, y, BlendOp::Source, clear);
            }
            _ => {}
        }
    }
    Ok((frames, turns))
}

fn size(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// As browsers have it, a frame too short to see shows for a tenth of a
/// second.
fn delay(num: u16, den: u16) -> Ms {
    let den = if den == 0 { 100 } else { den };
    let ms = f64::from(num) * 1000.0 / f64::from(den);
    if ms <= 10.0 { 100.0 } else { ms }
}

/// A row's pixels as RGBA, its colours multiplied by its alpha.
fn premultiplied(row: &[u8], kind: ColorType) -> impl Iterator<Item = [u8; 4]> + '_ {
    let samples = kind.samples();
    row.chunks_exact(samples).map(move |p| {
        let (r, g, b, a) = match *p {
            [v] => (v, v, v, 255),
            [v, a] => (v, v, v, a),
            [r, g, b] => (r, g, b, 255),
            [r, g, b, a] => (r, g, b, a),
            _ => (0, 0, 0, 0),
        };
        [times(r, a), times(g, a), times(b, a), a]
    })
}

fn times(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

struct Canvas {
    width: usize,
    data: Vec<u8>,
}

impl Canvas {
    fn draw(
        &mut self,
        x: usize,
        y: usize,
        blend: BlendOp,
        rows: impl Iterator<Item = impl Iterator<Item = [u8; 4]>>,
    ) {
        let lines = self.data.chunks_exact_mut(self.width.max(1) * 4).skip(y);
        for (line, row) in lines.zip(rows) {
            let line = line.as_chunks_mut::<4>().0.iter_mut().skip(x);
            for (under, over) in line.zip(row) {
                let [.., a] = over;
                *under = match blend {
                    BlendOp::Source => over,
                    BlendOp::Over => {
                        let mut out = over;
                        for (o, u) in out.iter_mut().zip(*under) {
                            *o = o.saturating_add(times(u, 255 - a));
                        }
                        out
                    }
                };
            }
        }
    }
}

#[cfg(test)]
#[path = "apng_test.rs"]
mod tests;
