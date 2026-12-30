// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Decoded images, and the textures cut from them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The most pixels along an image's side.
pub const MAX_IMAGE_SIDE: u32 = 1 << 15;

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Pixels to draw: 8-bit premultiplied sRGB, four bytes each in RGBA order,
/// rows top to bottom with no padding.
#[derive(Debug)]
pub struct Texture {
    id: u64,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Texture {
    pub(crate) fn new(width: u32, height: u32, data: Vec<u8>) -> Texture {
        Texture {
            id: next_id(),
            width,
            height,
            data,
        }
    }

    /// Unique in the process: a host can keep its GPU copy under this.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// The pixels passed for an image aren't four bytes for each of its pixels,
/// or it is empty or too large.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the pixels don't fit the image's size")]
pub struct BadImage;

/// A decoded image. Clones share the pixels, and images are equal when they
/// do.
#[derive(Clone, Debug)]
pub struct Image(Arc<Texture>);

impl PartialEq for Image {
    fn eq(&self, other: &Image) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Image {
    /// From 8-bit RGBA whose colours aren't multiplied by alpha, as PNG
    /// decoders give them.
    pub fn from_rgba(width: u32, height: u32, mut data: Vec<u8>) -> Result<Image, BadImage> {
        for p in data.as_chunks_mut::<4>().0 {
            let [r, g, b, a] = *p;
            let mul = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            *p = [mul(r), mul(g), mul(b), a];
        }
        Image::from_premultiplied(width, height, data)
    }

    /// From 8-bit RGBA whose colours are multiplied by alpha.
    pub fn from_premultiplied(
        width: u32,
        height: u32,
        mut data: Vec<u8>,
    ) -> Result<Image, BadImage> {
        let side = 1..=MAX_IMAGE_SIDE;
        if !side.contains(&width)
            || !side.contains(&height)
            || data.len() as u64 != u64::from(width) * u64::from(height) * 4
        {
            return Err(BadImage);
        }
        for p in data.as_chunks_mut::<4>().0 {
            let [r, g, b, a] = *p;
            *p = [r.min(a), g.min(a), b.min(a), a];
        }
        Ok(Image(Arc::new(Texture::new(width, height, data))))
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }
}

/// One picture at several densities, sorted from the least dense.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageSet(Vec<(Image, f32)>);

impl ImageSet {
    pub fn one(image: Image) -> ImageSet {
        ImageSet(vec![(image, 1.0)])
    }

    /// None if there is no image of a usable density.
    pub fn new(mut set: Vec<(Image, f32)>) -> Option<ImageSet> {
        set.retain(|(_, scale)| (0.01..=100.0).contains(scale));
        set.sort_by(|a, b| a.1.total_cmp(&b.1));
        (!set.is_empty()).then_some(ImageSet(set))
    }

    pub fn first(&self) -> Option<Image> {
        self.0.first().map(|(i, _)| i.clone())
    }

    /// The image to show at `scale`, and its size in CSS px.
    pub fn pick(&self, scale: f32) -> Option<(&Image, f32, f32)> {
        let (image, density) = self.0.iter().find(|(_, d)| *d >= scale).or(self.0.last())?;
        Some((
            image,
            image.width() as f32 / density,
            image.height() as f32 / density,
        ))
    }
}

/// A part of an image's halved copy: how often it's halved, then the part's
/// left, top, width and height in the copy's pixels.
type Part = (u32, u32, u32, u32, u32);

/// The textures cut from images, shared by every emote drawn with them.
#[derive(Default)]
pub struct Textures {
    parts: BTreeMap<(u64, Part), (Arc<Texture>, u64)>,
    bytes: usize,
    clock: u64,
}

impl Textures {
    /// The most bytes kept. Textures still shown elsewhere live on without
    /// this.
    pub const MAX_BYTES: usize = 64 << 20;

    pub fn new() -> Textures {
        Textures::default()
    }

    /// The bytes of the textures kept.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// `image` at half its size `level` times over.
    pub(crate) fn halved(&mut self, image: &Image, level: u32) -> Arc<Texture> {
        if level == 0 {
            return image.0.clone();
        }
        let (w, h) = (
            (image.width() >> level).max(1),
            (image.height() >> level).max(1),
        );
        self.keep(image, (level, 0, 0, w, h), |cache| {
            let from = cache.halved(image, level - 1);
            halve(&from, w, h)
        })
    }

    /// The part of `image`'s halved copy at `x`, `y`.
    pub(crate) fn part(
        &mut self,
        image: &Image,
        level: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> Arc<Texture> {
        self.keep(image, (level, x, y, w, h), |cache| {
            let from = cache.halved(image, level);
            let row = from.width as usize * 4;
            let mut data = Vec::with_capacity(w as usize * h as usize * 4);
            for line in from
                .data
                .chunks_exact(row)
                .skip(y as usize)
                .take(h as usize)
            {
                let start = x as usize * 4;
                data.extend_from_slice(line.get(start..start + w as usize * 4).unwrap_or_default());
            }
            data.resize(w as usize * h as usize * 4, 0);
            Texture::new(w, h, data)
        })
    }

    fn keep(
        &mut self,
        image: &Image,
        part: Part,
        make: impl FnOnce(&mut Self) -> Texture,
    ) -> Arc<Texture> {
        self.clock += 1;
        let key = (image.0.id, part);
        if let Some((texture, used)) = self.parts.get_mut(&key) {
            *used = self.clock;
            return texture.clone();
        }
        let texture = Arc::new(make(self));
        self.bytes += texture.data.len();
        while self.bytes > Self::MAX_BYTES
            && let Some(oldest) = self
                .parts
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
            && let Some((gone, _)) = self.parts.remove(&oldest)
        {
            self.bytes -= gone.data.len();
        }
        self.parts.insert(key, (texture.clone(), self.clock));
        texture
    }
}

/// `from` averaged down to `w` by `h`, about half its size.
fn halve(from: &Texture, w: u32, h: u32) -> Texture {
    // The source pixels each output pixel covers, and by how much.
    let spans = |from: u32, to: u32| -> Vec<Vec<(usize, f32)>> {
        let ratio = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * ratio, (i + 1) as f32 * ratio);
                (a as u32..(b.ceil() as u32).min(from))
                    .map(|s| {
                        (
                            s as usize,
                            (b.min(s as f32 + 1.0) - a.max(s as f32)) / ratio,
                        )
                    })
                    .collect()
            })
            .collect()
    };
    let (pixels, _) = from.data.as_chunks::<4>();
    let columns = spans(from.width, w);
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for rows in spans(from.height, h) {
        for column in &columns {
            let mut sum = [0.5f32; 4];
            for &(y, wy) in &rows {
                for &(x, wx) in column {
                    let p = pixels
                        .get(y * from.width as usize + x)
                        .copied()
                        .unwrap_or_default();
                    for (s, c) in sum.iter_mut().zip(p) {
                        *s += f32::from(c) * wx * wy;
                    }
                }
            }
            data.extend(sum.map(|s| s as u8));
        }
    }
    Texture::new(w, h, data)
}
