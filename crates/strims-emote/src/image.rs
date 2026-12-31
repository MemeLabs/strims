// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Images, still and animated, and the textures cut from them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use strims_base::time::Duration;

use crate::anim::Ms;

/// The most pixels along an image's side.
pub const MAX_IMAGE_SIDE: u32 = 1 << 16;
/// The most frames in an animated PNG.
pub const MAX_FRAMES: u32 = 512;
/// The most bytes a PNG's frames can take once decoded.
pub const MAX_PNG_BYTES: u64 = 32 << 20;

/// What reading a pixel from a file costs, next to cutting one.
pub(crate) const READING: u64 = 4;

pub(crate) fn next_id() -> u64 {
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

/// Why a PNG can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PngError {
    #[error("the PNG is damaged")]
    Damaged,
    #[error("the PNG has too many frames or pixels")]
    TooLarge,
}

/// A picture, still or animated, of a known size. Its pixels are here or, for
/// one still in its file, read when it's first drawn. Clones share it, and
/// images are equal when they do.
#[derive(Clone, Debug)]
pub struct Image {
    origin: Arc<Origin>,
    /// The one frame of it shown, or none for all of it in turn.
    frame: Option<usize>,
}

#[derive(Debug)]
struct Origin {
    id: u64,
    width: u32,
    height: u32,
    pixels: Pixels,
    /// Set once the pixels have been read, none if they can't be.
    film: OnceLock<Option<Film>>,
}

#[derive(Debug)]
enum Pixels {
    /// Its frames.
    Here(Vec<Arc<Texture>>),
    Png(Vec<u8>),
    /// A file for the host's [`Decoder`].
    Other(Vec<u8>),
}

/// When an animated image's frames show; a still one's has none.
#[derive(Clone, Debug, Default)]
struct Film {
    /// When each ends, from the start of a turn.
    ends: Vec<Ms>,
    /// How many turns it plays, none for no end.
    turns: Option<u32>,
}

impl Film {
    fn length(&self) -> Ms {
        self.ends.last().copied().unwrap_or_default()
    }

    /// The start of the turn that `t` is in and the frame showing, or none
    /// once it has played.
    fn place(&self, t: Ms) -> Option<(Ms, usize)> {
        let (t, length) = (t.max(0.0), self.length());
        if self.turns.is_some_and(|n| t >= length * f64::from(n)) {
            return None;
        }
        let start = (t / length).floor() * length;
        let frame = self.ends.partition_point(|end| start + end <= t);
        match frame < self.ends.len() {
            true => Some((start, frame)),
            false => Some((start + length, 0)),
        }
    }
}

/// The host's reader of images that aren't PNGs.
pub trait Decoder: Send {
    /// The picture in `file`, none if it can't be read. It has to be `width`
    /// by `height`, as its room says it is.
    fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image>;
}

impl PartialEq for Image {
    fn eq(&self, other: &Image) -> bool {
        Arc::ptr_eq(&self.origin, &other.origin) && self.index() == other.index()
    }
}

impl Image {
    fn new(width: u32, height: u32, pixels: Pixels, film: Option<Film>) -> Image {
        let origin = Origin {
            id: next_id(),
            width,
            height,
            pixels,
            film: film.map(Some).map(OnceLock::from).unwrap_or_default(),
        };
        Image {
            origin: Arc::new(origin),
            frame: None,
        }
    }

    /// From a PNG file, animated if the file is.
    pub fn from_png(file: &[u8]) -> Result<Image, PngError> {
        let (frames, turns) = crate::apng::read(file)?;
        let mut film = Film {
            ends: Vec::new(),
            turns,
        };
        let mut pixels = Vec::new();
        for (texture, delay) in frames {
            film.ends.push(film.length() + delay);
            pixels.push(Arc::new(texture));
        }
        let first = pixels.first().ok_or(PngError::Damaged)?;
        let (width, height) = (first.width, first.height);
        if pixels.len() == 1 {
            film = Film::default();
        }
        Ok(Image::new(width, height, Pixels::Here(pixels), Some(film)))
    }

    /// A PNG file that is read when it's first drawn. It is still until then,
    /// and never shows if it's damaged.
    pub fn later_png(file: Vec<u8>) -> Result<Image, PngError> {
        let (width, height) = crate::apng::size_of(&file)?;
        Ok(Image::new(width, height, Pixels::Png(file), None))
    }

    /// Another kind of file, `width` by `height`, which the [`Decoder`] reads
    /// when it's first drawn.
    pub fn later(file: Vec<u8>, width: u32, height: u32) -> Result<Image, BadImage> {
        let side = 1..=MAX_IMAGE_SIDE;
        let bytes = u64::from(width) * u64::from(height) * 4;
        if !side.contains(&width) || !side.contains(&height) || bytes > MAX_PNG_BYTES {
            return Err(BadImage);
        }
        Ok(Image::new(width, height, Pixels::Other(file), None))
    }

    /// An animation of stills of one size, each with how long it shows, that
    /// plays `turns` times or, with none, for ever.
    pub fn animated(frames: &[(Image, Duration)], turns: Option<u32>) -> Result<Image, BadImage> {
        let (first, _) = frames.first().ok_or(BadImage)?;
        let mut film = Film {
            ends: Vec::new(),
            turns,
        };
        let mut pixels = Vec::new();
        for (frame, shows) in frames {
            let texture = frame.here().ok_or(BadImage)?;
            if (frame.width(), frame.height()) != (first.width(), first.height()) {
                return Err(BadImage);
            }
            let shows = (shows.as_nanos() as f64 / 1e6).max(1.0);
            film.ends.push(film.length() + shows);
            pixels.push(texture);
        }
        if u32::try_from(pixels.len()).map_or(true, |n| n > MAX_FRAMES) {
            return Err(BadImage);
        }
        if pixels.len() == 1 {
            film = Film::default();
        }
        let (width, height) = (first.width(), first.height());
        Ok(Image::new(width, height, Pixels::Here(pixels), Some(film)))
    }

    /// Its pixels, if they needn't be read first.
    fn here(&self) -> Option<Arc<Texture>> {
        match &self.origin.pixels {
            Pixels::Here(frames) => frames.get(self.index()).cloned(),
            _ => None,
        }
    }

    /// `part`, if it's this and all of it.
    pub(crate) fn whole(&self, part: Part) -> Option<Arc<Texture>> {
        (part == Part::whole(self, 0)).then(|| self.here())?
    }

    /// Whether both are frames of one image.
    pub(crate) fn is_of(&self, other: &Image) -> bool {
        Arc::ptr_eq(&self.origin, &other.origin)
    }

    fn index(&self) -> usize {
        self.frame.unwrap_or(0)
    }

    fn film(&self) -> Option<&Film> {
        let film = self.origin.film.get()?.as_ref()?;
        (self.frame.is_none() && film.ends.len() > 1).then_some(film)
    }

    /// Whether its file, if it has one, has been read.
    pub(crate) fn is_read(&self) -> bool {
        self.origin.film.get().is_some()
    }

    /// Whether its file was found damaged.
    pub(crate) fn is_bad(&self) -> bool {
        matches!(self.origin.film.get(), Some(None))
    }

    /// What it shows `t` after it appears: a still image.
    pub(crate) fn at(&self, t: Ms) -> Image {
        let frame = self.film().map_or(self.index(), |film| {
            film.place(t)
                .map_or(film.ends.len() - 1, |(_, frame)| frame)
        });
        Image {
            origin: self.origin.clone(),
            frame: Some(frame),
        }
    }

    pub(crate) fn is_animated(&self) -> bool {
        self.film().is_some()
    }

    /// When it next shows another frame after `t`, if it will.
    pub(crate) fn next_change(&self, t: Ms) -> Option<Ms> {
        let film = self.film()?;
        let (start, frame) = film.place(t)?;
        let next = start + film.ends.get(frame)?;
        let over = film
            .turns
            .is_some_and(|n| next >= film.length() * f64::from(n));
        (!over).then_some(next)
    }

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
        let pixels = Pixels::Here(vec![Arc::new(Texture::new(width, height, data))]);
        Ok(Image::new(width, height, pixels, Some(Film::default())))
    }

    pub fn width(&self) -> u32 {
        self.origin.width
    }

    pub fn height(&self) -> u32 {
        self.origin.height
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

    pub(crate) fn images(&self) -> impl Iterator<Item = &Image> {
        self.0.iter().map(|(image, _)| image)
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

/// A part of an image's halved copy, which is a picture of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Part {
    /// How often it's halved.
    pub level: u32,
    /// Where it is in the copy, in the copy's pixels.
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Part {
    /// All of `image`'s copy.
    pub fn whole(image: &Image, level: u32) -> Part {
        Part {
            level,
            x: 0,
            y: 0,
            width: (image.width() >> level).max(1),
            height: (image.height() >> level).max(1),
        }
    }
}

type PartKey = (u64, usize, Part);

/// Textures by the parts of images they show, up to a size.
pub(crate) struct Parts {
    kept: BTreeMap<PartKey, (Arc<Texture>, u64)>,
    bytes: usize,
    clock: u64,
}

impl Parts {
    pub fn new() -> Parts {
        Parts {
            kept: BTreeMap::new(),
            bytes: 0,
            clock: 0,
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn find(&mut self, image: &Image, part: Part) -> Option<Arc<Texture>> {
        self.clock += 1;
        let (texture, used) = self.kept.get_mut(&(image.origin.id, image.index(), part))?;
        *used = self.clock;
        Some(texture.clone())
    }

    /// Keeps one more, and lets those longest unused go while there are more
    /// than `most` bytes.
    pub fn keep(&mut self, image: &Image, part: Part, texture: &Arc<Texture>, most: usize) {
        self.clock += 1;
        let key = (image.origin.id, image.index(), part);
        self.bytes += texture.data.len();
        if let Some((old, _)) = self.kept.insert(key, (texture.clone(), self.clock)) {
            self.bytes -= old.data.len();
        }
        while self.bytes > most
            && self.kept.len() > 1
            && let Some(oldest) = self
                .kept
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
            && let Some((gone, _)) = self.kept.remove(&oldest)
        {
            self.bytes -= gone.data.len();
        }
    }
}

/// The textures cut from images, shared by every emote drawn with them, and
/// the images read from files.
pub struct Textures {
    parts: Parts,
    decoder: Option<Box<dyn Decoder>>,
    /// The pixels made so far.
    made: u64,
}

impl Default for Textures {
    fn default() -> Textures {
        Textures::new()
    }
}

impl Textures {
    /// The most bytes kept. Textures still shown elsewhere live on without
    /// this.
    pub const MAX_BYTES: usize = 64 << 20;

    /// Reads no files but PNGs.
    pub fn new() -> Textures {
        Textures {
            parts: Parts::new(),
            decoder: None,
            made: 0,
        }
    }

    pub fn with_decoder(decoder: Box<dyn Decoder>) -> Textures {
        Textures {
            decoder: Some(decoder),
            ..Textures::new()
        }
    }

    /// The bytes of the textures kept.
    pub fn bytes(&self) -> usize {
        self.parts.bytes()
    }

    pub(crate) fn made(&self) -> u64 {
        self.made
    }

    fn keep(&mut self, image: &Image, part: Part, texture: Texture) -> Arc<Texture> {
        self.made += u64::from(texture.width) * u64::from(texture.height);
        let texture = Arc::new(texture);
        self.parts.keep(image, part, &texture, Self::MAX_BYTES);
        texture
    }

    /// `image`'s pixels, read from its file if need be.
    fn pixels(&mut self, image: &Image) -> Option<Arc<Texture>> {
        let read = match &image.origin.pixels {
            Pixels::Here(_) => return image.here(),
            _ if image.is_bad() => return None,
            pixels => {
                let whole = Part::whole(image, 0);
                if let Some(texture) = self.parts.find(image, whole) {
                    return Some(texture);
                }
                match pixels {
                    Pixels::Png(file) => Image::from_png(file).ok(),
                    Pixels::Other(file) => self
                        .decoder
                        .as_mut()
                        .and_then(|d| d.decode(file, image.width(), image.height())),
                    Pixels::Here(_) => None,
                }
            }
        };
        let size = (image.width(), image.height());
        let read = read.filter(|r| (r.width(), r.height()) == size);
        let frames = match read
            .as_ref()
            .map(|r| (&r.origin.pixels, r.origin.film.get()))
        {
            Some((Pixels::Here(frames), Some(Some(film)))) => {
                image.origin.film.get_or_init(|| Some(film.clone()));
                frames
            }
            _ => {
                image.origin.film.get_or_init(|| None);
                return None;
            }
        };
        for (frame, texture) in frames.iter().enumerate() {
            self.made += READING * u64::from(size.0) * u64::from(size.1);
            let image = Image {
                origin: image.origin.clone(),
                frame: Some(frame),
            };
            let whole = Part::whole(&image, 0);
            self.parts.keep(&image, whole, texture, Self::MAX_BYTES);
        }
        frames.get(image.index()).cloned()
    }

    /// `image` at half its size `level` times over.
    fn halved(&mut self, image: &Image, level: u32) -> Option<Arc<Texture>> {
        if level == 0 {
            return self.pixels(image);
        }
        let whole = Part::whole(image, level);
        if let Some(texture) = self.parts.find(image, whole) {
            return Some(texture);
        }
        let from = self.halved(image, level - 1)?;
        let halved = halve(&from, whole.width, whole.height);
        Some(self.keep(image, whole, halved))
    }

    /// None if the image's file can't be read.
    pub(crate) fn part(&mut self, image: &Image, part: Part) -> Option<Arc<Texture>> {
        if part == Part::whole(image, part.level) {
            return self.halved(image, part.level);
        }
        if let Some(texture) = self.parts.find(image, part) {
            return Some(texture);
        }
        let from = self.halved(image, part.level)?;
        let (w, h) = (part.width as usize, part.height as usize);
        let mut data = Vec::with_capacity(w * h * 4);
        for line in from
            .data
            .chunks_exact(from.width as usize * 4)
            .skip(part.y as usize)
            .take(h)
        {
            let start = part.x as usize * 4;
            data.extend_from_slice(line.get(start..start + w * 4).unwrap_or_default());
        }
        data.resize(w * h * 4, 0);
        let cut = Texture::new(part.width, part.height, data);
        Some(self.keep(image, part, cut))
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
