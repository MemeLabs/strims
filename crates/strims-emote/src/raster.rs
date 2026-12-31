// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Pixels: images, fills, filters and masks drawn into textures, and layers
//! drawn into one picture.

use std::sync::Arc;

use tiny_skia::{
    BlendMode, FillRule, FilterQuality, Paint as Brush, PathBuilder, Pattern, Pixmap, PixmapRef,
    SpreadMode, Transform,
};

use crate::Layer;
use crate::geom::{Matrix, Polygon, Rect};
use crate::image::{Image, Part, Texture, Textures};
use crate::scene::{Fill, Group, Item, Kind, Mask, Paint, Shadow, tiles};
use crate::value::{Filter, Gradient, Len, Rgba, Stop};

/// The most px along a side of a texture that a group is drawn into.
const MAX_SIDE: f32 = 1024.0;
/// The most textures of its own an emote keeps, and their bytes.
const MAX_KEPT: usize = 128;
const MAX_KEPT_BYTES: usize = 4 << 20;
/// The most fill tiles drawn into a texture.
const MAX_TILES: usize = 1024;

/// What drawing textures for one frame may cost, in pixels times the steps
/// each takes: whatever is left out of a hostile sheet's frame isn't drawn.
const MAX_COST: u64 = 12 << 20;
/// The standard deviation, in pixels, from which a blur is approximated by
/// three averages, whose cost doesn't grow with it.
const WIDE_BLUR: f32 = 8.0;
/// The standard deviation, in pixels, that a shadow is still blurred at when
/// it's drawn smaller than it shows.
const FINE_BLUR: f32 = 4.0;

/// How a group is laid on a texture's pixels: `x px = x * sx + dx`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    sx: f32,
    sy: f32,
    dx: f32,
    dy: f32,
    width: u32,
    height: u32,
}

/// The textures an emote's groups were drawn into, latest used last.
pub struct Cache {
    kept: Vec<(Group, Grid, Arc<Texture>)>,
    bytes: usize,
    drawn: u64,
    /// How many are kept at most, and their bytes.
    most: (usize, usize),
}

impl Default for Cache {
    fn default() -> Cache {
        Cache::new(MAX_KEPT, MAX_KEPT_BYTES)
    }
}

impl Cache {
    pub fn new(most: usize, most_bytes: usize) -> Cache {
        Cache {
            kept: Vec::new(),
            bytes: 0,
            drawn: 0,
            most: (most, most_bytes),
        }
    }

    /// Textures drawn so far.
    pub fn drawn(&self) -> u64 {
        self.drawn
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn find(&mut self, group: &Group, grid: &Grid) -> Option<Arc<Texture>> {
        let at = self
            .kept
            .iter()
            .rposition(|(g, r, _)| r == grid && g == group)?;
        let hit = self.kept.remove(at);
        let texture = hit.2.clone();
        self.kept.push(hit);
        Some(texture)
    }

    pub(crate) fn keep(&mut self, group: &Group, grid: Grid, texture: &Arc<Texture>) {
        self.drawn += 1;
        self.bytes += texture.data().len();
        self.kept.push((group.clone(), grid, texture.clone()));
        let (most, most_bytes) = self.most;
        while self.kept.len() > most || (self.bytes > most_bytes && self.kept.len() > 1) {
            self.bytes -= self.kept.remove(0).2.data().len();
        }
    }
}

/// Turns a scene into layers.
pub struct Rasterizer<'a> {
    textures: &'a mut Textures,
    cache: &'a mut Cache,
    left: u64,
}

/// Where an item's parent is drawn.
pub(crate) struct Onto<'a> {
    matrix: Matrix,
    clip: &'a Polygon,
    opacity: f32,
    moving: bool,
}

/// Where the pictures in layers come from.
pub(crate) trait Shelf {
    /// A part of an image. In its place there may be the whole of an earlier
    /// layer, or nothing.
    fn part(&mut self, image: &Image, part: Part) -> Option<Cut>;

    /// A group drawn on a grid, or as it was on an earlier one.
    fn drawn(&mut self, group: &Group, grid: Grid) -> Option<(Arc<Texture>, Grid)>;

    /// Told of the layer that shows the part last asked for.
    fn shown(&mut self, _: &Layer) {}

    /// `group`'s layers, `matrix` onto the output and seen only in `clip`.
    fn layers(&mut self, group: &Group, matrix: Matrix, clip: &Polygon) -> Vec<Layer> {
        let mut out = Vec::new();
        self.group(
            group,
            &Onto {
                matrix,
                clip,
                opacity: 1.0,
                moving: false,
            },
            &mut out,
        );
        out
    }

    fn group(&mut self, group: &Group, onto: &Onto<'_>, out: &mut Vec<Layer>) {
        // Things that overlap can't be faded one by one.
        if group.is_apart() || (onto.opacity < 1.0 && group.items.len() > 1) {
            let Some((texture, matrix)) = self.texture(group, onto) else {
                return;
            };
            return push(texture, matrix, onto, BlendMode::SourceOver, out);
        }
        for item in &group.items {
            self.item(item, onto, out);
        }
    }

    fn item(&mut self, item: &Item, onto: &Onto<'_>, out: &mut Vec<Layer>) {
        let clip = match &item.clip {
            Some(c) => &onto.clip.meet(&c.map(onto.matrix)),
            None => onto.clip,
        };
        if clip.points().is_empty() {
            return;
        }
        let matrix = onto.matrix.of(item.matrix);
        let moving = onto.moving || item.moving;
        let onto = Onto {
            matrix,
            clip,
            opacity: onto.opacity * item.opacity,
            moving,
        };
        match &item.kind {
            // Within a group whose items blend, each is one layer.
            Kind::Group(group) if item.blend == BlendMode::SourceOver => {
                self.group(group, &onto, out)
            }
            Kind::Group(group) => {
                let Some((texture, matrix)) = self.texture(group, &onto) else {
                    return;
                };
                push(texture, matrix, &onto, item.blend, out);
            }
            Kind::Image(image, rect) => {
                let Some((part, matrix)) = cut(image, *rect, &onto) else {
                    return;
                };
                match self.part(image, part) {
                    Some(Cut::Now(texture)) => {
                        let before = out.len();
                        push(texture, matrix, &onto, item.blend, out);
                        if let Some(layer) = out.get(before) {
                            self.shown(layer);
                        }
                    }
                    Some(Cut::Before(layer)) => out.push(layer),
                    None => {}
                }
            }
            Kind::Fills(_) | Kind::Shadow(_) => {
                let plain = Item {
                    matrix: Matrix::IDENTITY,
                    clip: None,
                    opacity: 1.0,
                    moving: false,
                    ..item.clone()
                };
                let alone = Group {
                    items: vec![plain],
                    ..Group::default()
                };
                let Some((texture, matrix)) = self.texture(&alone, &onto) else {
                    return;
                };
                push(texture, matrix, &onto, item.blend, out);
            }
        }
    }

    /// `group` drawn into a texture, and the texture's matrix.
    fn texture(&mut self, group: &Group, onto: &Onto<'_>) -> Option<(Arc<Texture>, Matrix)> {
        let m = onto.matrix;
        let mut bounds = bounds(group);
        let (sx, sy) = m.stretch();
        if bounds.width * sx > MAX_SIDE || bounds.height * sy > MAX_SIDE {
            // Only what shows, not all of it blurred, with what filters bring
            // into that from around it.
            let shown = onto.clip.map(m.invert()?).bounds();
            bounds = bounds.meet(shown.grow(reach(&group.filter)));
        }
        if bounds.is_empty() {
            return None;
        }
        // Rounded so that a turning group keeps its texture.
        let tidy = |v: f32, side: f32| {
            ((v * 64.0).round() / 64.0)
                .max(1.0 / 64.0)
                .min(MAX_SIDE / side.max(1.0))
        };
        let (sx, sy) = (tidy(sx, bounds.width), tidy(sy, bounds.height));
        // Lined up with the output's pixels where it holds still on them.
        let phase = |v: f32| ((v - v.floor()) * 64.0).round() / 64.0;
        let (px, py) = if m.upright() && !onto.moving {
            (phase(m.e), phase(m.f))
        } else {
            (0.0, 0.0)
        };
        let (left, top) = (
            (bounds.x * sx + px - 0.01).floor(),
            (bounds.y * sy + py - 0.01).floor(),
        );
        let (right, bottom) = (
            (bounds.right() * sx + px + 0.01).ceil(),
            (bounds.bottom() * sy + py + 0.01).ceil(),
        );
        let (dx, dy) = (px - left, py - top);
        let grid = Grid {
            sx,
            sy,
            dx,
            dy,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        let (texture, Grid { sx, sy, dx, dy, .. }) = self.drawn(group, grid)?;
        Some((
            texture,
            m.of(Matrix {
                a: 1.0 / sx,
                d: 1.0 / sy,
                e: -dx / sx,
                f: -dy / sy,
                ..Matrix::IDENTITY
            }),
        ))
    }
}

/// A part of an image to show.
pub(crate) enum Cut {
    Now(Arc<Texture>),
    Before(Layer),
}

/// The part of `image` that shows, halved while it's twice the size it
/// shows at, and that part's matrix.
fn cut(image: &Image, rect: Rect, onto: &Onto<'_>) -> Option<(Part, Matrix)> {
    if rect.is_empty() {
        return None;
    }
    let full = onto
        .matrix
        .of(Matrix::translate(rect.x, rect.y))
        .of(Matrix::scale(
            rect.width / image.width() as f32,
            rect.height / image.height() as f32,
        ));
    let (sx, sy) = full.stretch();
    // Never below the size shown, either way; as Chromium picks them.
    let shrink = -sx.max(sy).log2();
    let deepest = image.width().min(image.height()).ilog2();
    // A NaN casts to zero.
    let level = ((shrink + 1e-3).floor().max(0.0) as u32).min(deepest);
    let (w, h) = (
        (image.width() >> level).max(1),
        (image.height() >> level).max(1),
    );
    let matrix = full.of(Matrix::scale(
        image.width() as f32 / w as f32,
        image.height() as f32 / h as f32,
    ));
    let shown = onto
        .clip
        .map(matrix.invert()?)
        .bounds()
        .meet(Rect::sized(w as f32, h as f32));
    if shown.is_empty() {
        return None;
    }
    // Rounding error in the matrix mustn't show another column.
    let (left, top) = ((shown.x + 0.01).floor(), (shown.y + 0.01).floor());
    let (right, bottom) = (
        (shown.right() - 0.01).ceil().min(w as f32),
        (shown.bottom() - 0.01).ceil().min(h as f32),
    );
    let (part_w, part_h) = ((right - left).max(1.0), (bottom - top).max(1.0));
    if part_w * part_h * 2.0 > (w as f32) * (h as f32) {
        return Some((Part::whole(image, level), matrix));
    }
    let part = Part {
        level,
        x: left as u32,
        y: top as u32,
        width: part_w as u32,
        height: part_h as u32,
    };
    Some((part, matrix.of(Matrix::translate(left, top))))
}

/// Draws what isn't kept yet.
impl Shelf for Rasterizer<'_> {
    fn part(&mut self, image: &Image, part: Part) -> Option<Cut> {
        self.textures.part(image, part).map(Cut::Now)
    }

    fn drawn(&mut self, group: &Group, grid: Grid) -> Option<(Arc<Texture>, Grid)> {
        if let Some(texture) = self.cache.find(group, &grid) {
            return Some((texture, grid));
        }
        let texture = Arc::new(self.draw(group, grid)?);
        self.cache.keep(group, grid, &texture);
        Some((texture, grid))
    }
}

impl<'a> Rasterizer<'a> {
    /// For one frame, or one job.
    pub fn new(textures: &'a mut Textures, cache: &'a mut Cache) -> Rasterizer<'a> {
        Rasterizer {
            textures,
            cache,
            left: MAX_COST,
        }
    }

    /// What it has drawn so far cost.
    pub fn spent(&self) -> u64 {
        MAX_COST - self.left
    }

    /// Draws `group`, and none that costs too much.
    pub fn draw(&mut self, group: &Group, grid: Grid) -> Option<Texture> {
        let fills = |f: &[Fill]| f.len() as u64;
        let steps = group
            .items
            .iter()
            .fold(1 + 2 * group.filter.len() as u64, |n, i| match &i.kind {
                Kind::Fills(f) => n + 1 + fills(f),
                _ => n + 1,
            })
            + group.mask.as_ref().map_or(0, |m| 1 + fills(&m.fills));
        self.left = self
            .left
            .checked_sub(steps * u64::from(grid.width) * u64::from(grid.height))?;
        let mut pixmap = Pixmap::new(grid.width, grid.height)?;
        let matrix = Matrix {
            a: grid.sx,
            d: grid.sy,
            e: grid.dx,
            f: grid.dy,
            ..Matrix::IDENTITY
        };
        let all = Polygon::from(Rect::sized(grid.width as f32, grid.height as f32));
        for (i, item) in group.items.iter().enumerate() {
            if matches!(item.kind, Kind::Fills(_) | Kind::Shadow(_)) {
                let straight = i == 0
                    && item.clip.is_none()
                    && item.opacity >= 1.0
                    && item.blend == BlendMode::SourceOver;
                if straight {
                    self.paint(&mut pixmap, &item.kind, matrix.of(item.matrix));
                    continue;
                }
                let clip = item
                    .clip
                    .as_ref()
                    .map_or_else(|| all.clone(), |c| all.meet(&c.map(matrix)));
                let mut own = Pixmap::new(grid.width, grid.height)?;
                self.paint(&mut own, &item.kind, matrix.of(item.matrix));
                let brush = Look {
                    opacity: item.opacity,
                    blend: item.blend,
                };
                draw(&mut pixmap, own.as_ref(), Matrix::IDENTITY, &clip, brush);
                continue;
            }
            let mut layers = Vec::new();
            self.item(
                item,
                &Onto {
                    matrix,
                    clip: &all,
                    opacity: 1.0,
                    moving: false,
                },
                &mut layers,
            );
            for layer in &layers {
                paint(&mut pixmap, layer, Matrix::IDENTITY);
            }
        }
        for f in &group.filter {
            pixmap = filter(pixmap, *f, grid)?;
        }
        if let Some(mask) = &group.mask {
            self.mask(&mut pixmap, mask, matrix)?;
        }
        Some(Texture::new(grid.width, grid.height, pixmap.take()))
    }

    /// Draws a shadow or fills on an empty `onto`.
    fn paint(&mut self, onto: &mut Pixmap, kind: &Kind, matrix: Matrix) {
        match kind {
            Kind::Shadow(s) => {
                self.shadow(onto, s, matrix);
            }
            Kind::Fills(fills) => fills.iter().for_each(|f| self.fill(onto, f, matrix)),
            _ => {}
        }
    }

    fn shadow(&mut self, onto: &mut Pixmap, s: &Shadow, matrix: Matrix) -> Option<()> {
        let (sx, sy) = matrix.stretch();
        let (sx, sy) = (s.blur * sx, s.blur * sy);
        let page = Rect::sized(onto.width() as f32, onto.height() as f32);
        let shape = s.shape.map(matrix);
        // With what blurs into the page from beyond it.
        let reach = 3.0 * sx.max(sy) + 1.0;
        let area = shape.bounds().grow(reach).meet(page.grow(reach));
        if area.is_empty() {
            return None;
        }
        let (left, top) = (area.x.floor(), area.y.floor());
        // A wide blur leaves no detail that needs every pixel.
        let coarse = (sx.min(sy) / FINE_BLUR).floor().clamp(1.0, 16.0);
        let (sx, sy) = (sx / coarse, sy / coarse);
        let (width, height) = (
            ((area.right() - left) / coarse).ceil() as u32,
            ((area.bottom() - top) / coarse).ceil() as u32,
        );
        let steps = if s.blur > 0.0 { 4 } else { 1 };
        self.left = self
            .left
            .checked_sub(steps * u64::from(width) * u64::from(height))?;
        let mut own = Pixmap::new(width, height)?;
        let mut brush = Brush {
            anti_alias: true,
            ..Brush::default()
        };
        let at = Matrix::translate(left, top).of(Matrix::scale(coarse, coarse));
        fill_shape(&mut own, &shape.map(at.invert()?), &brush);
        blur(&mut own, sx, sy);
        let Rgba { r, g, b, a } = s.color;
        for p in own.data_mut().as_chunks_mut::<4>().0 {
            let alpha = f32::from(p[3]) * a;
            *p = [r * alpha, g * alpha, b * alpha, alpha].map(|v| (v + 0.5) as u8);
        }
        let look = Look {
            opacity: 1.0,
            blend: BlendMode::SourceOver,
        };
        draw(onto, own.as_ref(), at, &page.into(), look);
        brush.blend_mode = BlendMode::DestinationOut;
        fill_shape(onto, &s.hole.map(matrix), &brush);
        Some(())
    }

    fn fill(&mut self, onto: &mut Pixmap, f: &Fill, matrix: Matrix) {
        let clip = Polygon::from(f.area).map(matrix);
        let look = Look {
            opacity: 1.0,
            blend: f.blend,
        };
        match &f.paint {
            Paint::Image(image) => {
                for tile in tiles(f).take(MAX_TILES) {
                    let at = Onto {
                        matrix,
                        clip: &clip,
                        opacity: 1.0,
                        moving: false,
                    };
                    if let Some((part, matrix)) = cut(image, tile, &at)
                        && let Some(texture) = self.textures.part(image, part)
                        && let Some(pixels) =
                            PixmapRef::from_bytes(texture.data(), texture.width(), texture.height())
                    {
                        draw(onto, pixels, matrix, &clip, look);
                    }
                }
            }
            Paint::Color(_) | Paint::Gradient(_) => {
                let within = |repeats: bool, from: f32, size: f32, start: f32, area: f32| {
                    repeats || (from < start + area && from + size > start)
                };
                let (tile, area) = (f.tile, f.area);
                if !within(f.repeat.0, tile.x, tile.width, area.x, area.width)
                    || !within(f.repeat.1, tile.y, tile.height, area.y, area.height)
                {
                    return;
                }
                let Some(mut pixels) = Pixmap::new(onto.width(), onto.height()) else {
                    return;
                };
                shade(&mut pixels, f, matrix);
                draw(onto, pixels.as_ref(), Matrix::IDENTITY, &clip, look);
            }
        }
    }

    fn mask(&mut self, pixmap: &mut Pixmap, mask: &Mask, matrix: Matrix) -> Option<()> {
        let mut cover = Pixmap::new(pixmap.width(), pixmap.height())?;
        for f in &mask.fills {
            self.fill(&mut cover, f, matrix);
        }
        for (p, c) in pixmap
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(cover.data().as_chunks::<4>().0)
        {
            let [.., a] = *c;
            *p = p.map(|v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8);
        }
        Some(())
    }
}

fn push(
    texture: Arc<Texture>,
    matrix: Matrix,
    onto: &Onto<'_>,
    blend: BlendMode,
    out: &mut Vec<Layer>,
) {
    let quad =
        Polygon::from(Rect::sized(texture.width() as f32, texture.height() as f32)).map(matrix);
    let clip = if onto.clip.contains(&quad) {
        None
    } else {
        // Only what shows of the clip, in case it's much larger.
        let shown = onto.clip.meet(&quad.bounds().grow(1.0).into());
        if shown.points().is_empty() || shown.meet(&quad).points().is_empty() {
            return;
        }
        Some(shown)
    };
    if onto.opacity > 0.0 {
        out.push(Layer {
            texture,
            matrix,
            opacity: onto.opacity.min(1.0),
            clip,
            blend,
        });
    }
}

/// How far filters carry what they're given.
fn reach(filters: &[Filter]) -> f32 {
    filters.iter().fold(0.0, |reach, f| match *f {
        Filter::Blur(sigma) => reach + 3.0 * sigma,
        Filter::Shadow { x, y, blur, .. } => reach + 3.0 * blur + x.abs().max(y.abs()),
        _ => reach,
    })
}

/// What a group can paint on, in its own coordinates.
fn bounds(group: &Group) -> Rect {
    let mut all = Rect::default();
    for item in &group.items {
        let own = match &item.kind {
            Kind::Image(_, rect) => *rect,
            Kind::Fills(fills) => fills.iter().fold(Rect::default(), |r, f| r.join(f.area)),
            Kind::Shadow(s) => s.shape.bounds().grow(3.0 * s.blur),
            Kind::Group(group) => bounds(group),
        };
        let mut own = Polygon::from(own).map(item.matrix).bounds();
        if let Some(clip) = &item.clip {
            own = own.meet(clip.bounds());
        }
        all = all.join(own);
    }
    for f in &group.filter {
        all = match *f {
            Filter::Blur(sigma) => all.grow(3.0 * sigma),
            Filter::Shadow { x, y, blur, .. } => all.join(
                Rect {
                    x: all.x + x,
                    y: all.y + y,
                    ..all
                }
                .grow(3.0 * blur),
            ),
            _ => all,
        };
    }
    match &group.mask {
        Some(mask) => all.meet(mask.area),
        None => all,
    }
}

#[derive(Clone, Copy)]
struct Look {
    opacity: f32,
    blend: BlendMode,
}

/// Draws `pixels` through `matrix`, within `clip`.
fn draw(onto: &mut Pixmap, pixels: PixmapRef<'_>, matrix: Matrix, clip: &Polygon, look: Look) {
    let quad =
        Polygon::from(Rect::sized(pixels.width() as f32, pixels.height() as f32)).map(matrix);
    let shape = quad.meet(clip);
    // tiny-skia leaves its own opacity out of a path's partly covered edges.
    let faded: Vec<u8>;
    let mut pixels = pixels;
    if look.opacity < 1.0 {
        let keep = (look.opacity.max(0.0) * 256.0 + 0.5) as u16;
        faded = pixels
            .data()
            .iter()
            .map(|v| ((u16::from(*v) * keep + 128) >> 8) as u8)
            .collect();
        let Some(copy) = PixmapRef::from_bytes(&faded, pixels.width(), pixels.height()) else {
            return;
        };
        pixels = copy;
    }
    if let Some(rect) = shape.as_rect() {
        let size = (pixels.width() as f32, pixels.height() as f32);
        // Whether over the whole picture a turn moves nothing.
        let none = |x: f32, y: f32| (x * size.0).abs() < 1e-3 && (y * size.1).abs() < 1e-3;
        let direct = matches!(look.blend, BlendMode::SourceOver | BlendMode::Screen);
        if direct && none(matrix.b, matrix.c) {
            return stamp(onto, pixels, matrix, rect, look.blend);
        }
        if direct && none(matrix.a, matrix.d) {
            // Turned on its side, it's upright.
            let turned = on_its_side(pixels);
            let matrix = Matrix {
                a: matrix.c,
                b: 0.0,
                c: 0.0,
                d: matrix.b,
                ..matrix
            };
            if let Some(pixels) =
                PixmapRef::from_bytes(turned.as_flattened(), pixels.height(), pixels.width())
            {
                return stamp(onto, pixels, matrix, rect, look.blend);
            }
        }
    }
    sample(onto, pixels, matrix, &shape, look.blend);
}

/// Draws the part of `pixels` in `shape` through any matrix.
fn sample(
    onto: &mut Pixmap,
    pixels: PixmapRef<'_>,
    matrix: Matrix,
    shape: &Polygon,
    blend: BlendMode,
) {
    let Matrix {
        mut a,
        b,
        c,
        d,
        e,
        f,
    } = matrix;
    if a == 1.0 && (e.fract() != 0.0 || f.fract() != 0.0) {
        // tiny-skia doesn't interpolate a plain translation.
        a += 1e-6;
    }
    let brush = Brush {
        shader: Pattern::new(
            pixels,
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.0,
            Transform::from_row(a, b, c, d, e, f),
        ),
        blend_mode: blend,
        anti_alias: true,
        ..Brush::default()
    };
    fill_shape(onto, shape, &brush);
}

fn on_its_side(pixels: PixmapRef<'_>) -> Vec<[u8; 4]> {
    let (width, height) = (pixels.width() as usize, pixels.height() as usize);
    let from = pixels.data().as_chunks::<4>().0;
    let column = |x: usize| from.iter().skip(x).step_by(width.max(1)).take(height);
    (0..width).flat_map(column).copied().collect()
}

/// Draws the part of `pixels` in `rect` through a matrix that doesn't turn:
/// pixels wholly in it here, much faster, and its partly covered edges as any
/// shape. It blends as normal or as a screen.
fn stamp(onto: &mut Pixmap, pixels: PixmapRef<'_>, matrix: Matrix, rect: Rect, blend: BlendMode) {
    let page = Rect::sized(onto.width() as f32, onto.height() as f32);
    let rect = rect.meet(page);
    if rect.is_empty() {
        return;
    }
    // A thousandth of a pixel covers one, or doesn't.
    let (left, top) = ((rect.x - 1e-3).ceil(), (rect.y - 1e-3).ceil());
    let (right, bottom) = (
        (rect.right() + 1e-3).floor(),
        (rect.bottom() + 1e-3).floor(),
    );
    // So few are sooner done at once with the edges.
    if right <= left || bottom <= top || (right - left) * (bottom - top) < 64.0 {
        return sample(onto, pixels, matrix, &rect.into(), blend);
    }
    for edge in [
        Rect::between(rect.x, rect.y, rect.right(), top),
        Rect::between(rect.x, bottom, rect.right(), rect.bottom()),
        Rect::between(rect.x, top, left, bottom),
        Rect::between(right, top, rect.right(), bottom),
    ] {
        if edge.width > 1e-3 && edge.height > 1e-3 {
            sample(onto, pixels, matrix, &edge.into(), blend);
        }
    }

    let (columns, rows) = (left as usize..right as usize, top as usize..bottom as usize);
    let stride = onto.width() as usize;
    let (width, height) = (pixels.width() as usize, pixels.height() as usize);
    let from = pixels.data().as_chunks::<4>().0;
    let lines = onto
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .chunks_exact_mut(stride)
        .enumerate()
        .take(rows.end)
        .skip(rows.start)
        .filter_map(|(y, line)| Some((y, line.get_mut(columns.clone())?)));

    let screens = blend == BlendMode::Screen;
    if matrix.moves() {
        let put = if screens { screen } else { over };
        let x = columns.start as i64 - matrix.e as i64;
        for (y, line) in lines {
            let row = usize::try_from(y as i64 - matrix.f as i64).ok();
            let row = row.and_then(|y| from.chunks_exact(width).nth(y));
            let row = row.and_then(|row| row.get(usize::try_from(x).ok()?..));
            if let Some(row) = row {
                put(line, row);
            }
        }
        return;
    }

    // Between which two of `count` pixels one falls, and how far along.
    let between = |at: usize, scale: f32, start: f32, count: usize| {
        let v = (at as f32 + 0.5 - start) / scale - 0.5;
        let near = v.floor();
        let inside = |v: f32| (v.max(0.0) as usize).min(count - 1);
        (inside(near), inside(near + 1.0), v - near)
    };
    let across: Vec<(usize, usize, f32)> = columns
        .clone()
        .map(|x| between(x, matrix.a, matrix.e, width))
        .collect();
    let stretch = |y: usize, out: &mut Vec<Rgba32>| {
        let row = from.chunks_exact(width).nth(y).unwrap_or_default();
        let at = |x: usize| row.get(x).copied().unwrap_or_default().map(f32::from);
        out.clear();
        out.extend(across.iter().map(|(a, b, t)| mixed(&at(*a), &at(*b), *t)));
    };
    // The two rows last stretched, which the next line most often needs again.
    let (mut upper, mut lower) = ((usize::MAX, Vec::new()), (usize::MAX, Vec::new()));
    for (y, line) in lines {
        let (a, b, t) = between(y, matrix.d, matrix.f, height);
        if upper.0 != a {
            std::mem::swap(&mut upper, &mut lower);
        }
        for (kept, wanted) in [(&mut upper, a), (&mut lower, b)] {
            if kept.0 != wanted {
                stretch(wanted, &mut kept.1);
                kept.0 = wanted;
            }
        }
        for ((under, p), q) in line.iter_mut().zip(&upper.1).zip(&lower.1) {
            let p = mixed(p, q, t);
            let hides = if screens { p } else { [p[3]; 4] };
            let mut out = [0.0; 4];
            for (((o, p), u), h) in out.iter_mut().zip(p).zip(*under).zip(hides) {
                *o = (p + f32::from(u) * (1.0 - h / 255.0)).min(255.0);
            }
            *under = out.map(byte);
        }
    }
}

fn mixed(a: &Rgba32, b: &Rgba32, t: f32) -> Rgba32 {
    let mut out = *a;
    for (o, b) in out.iter_mut().zip(b) {
        *o += (b - *o) * t;
    }
    out
}

/// `v`, from 0 to 255, rounded. Unlike `as`, compilers do many of it at once.
fn byte(v: f32) -> u8 {
    // From here on, floats are a whole apart, and halves go to the even one.
    (v + 8_388_608.0).to_bits() as u8
}

/// The product of two parts of 255, rounded.
fn product(a: u8, b: u8) -> u8 {
    let v = u16::from(a) * u16::from(b) + 128;
    ((v + (v >> 8)) >> 8) as u8
}

/// Puts a row of pixels over another.
fn over(line: &mut [[u8; 4]], row: &[[u8; 4]]) {
    for (under, p) in line.iter_mut().zip(row) {
        let left = 255 - p[3];
        let mut out = *p;
        for (o, u) in out.iter_mut().zip(*under) {
            *o = o.saturating_add(product(u, left));
        }
        *under = out;
    }
}

/// Screens a row of pixels with another.
fn screen(line: &mut [[u8; 4]], row: &[[u8; 4]]) {
    let (line, row) = (line.as_flattened_mut(), row.as_flattened());
    for (under, p) in line.iter_mut().zip(row) {
        *under = p.wrapping_add(*under - product(*p, *under));
    }
}

fn fill_shape(onto: &mut Pixmap, shape: &Polygon, brush: &Brush<'_>) {
    let page = Rect::sized(onto.width() as f32, onto.height() as f32);
    let shape = shape.meet(&page.into());
    let mut path = PathBuilder::new();
    let mut points = shape.points().iter();
    let Some((x, y)) = points.next() else { return };
    path.move_to(*x, *y);
    points.for_each(|(x, y)| path.line_to(*x, *y));
    path.close();
    if let Some(path) = path.finish() {
        onto.fill_path(&path, brush, FillRule::Winding, Transform::identity(), None);
    }
}

/// Draws a layer, moved by `matrix`.
pub fn paint(onto: &mut Pixmap, layer: &Layer, matrix: Matrix) {
    let texture = &layer.texture;
    let Some(pixels) = PixmapRef::from_bytes(texture.data(), texture.width(), texture.height())
    else {
        return;
    };
    let page = || Polygon::from(Rect::sized(onto.width() as f32, onto.height() as f32));
    let clip = layer.clip.as_ref().map_or_else(page, |c| c.map(matrix));
    draw(
        onto,
        pixels,
        matrix.of(layer.matrix),
        &clip,
        Look {
            opacity: layer.opacity,
            blend: layer.blend,
        },
    );
}

/// Colours every pixel of `onto` as `f`'s colour or gradient has it.
fn shade(onto: &mut Pixmap, f: &Fill, matrix: Matrix) {
    let Some(back) = matrix.invert() else { return };
    let (w, h) = (f.tile.width, f.tile.height);
    match &f.paint {
        Paint::Gradient(Gradient::Linear { degrees, stops }) => {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let length = (w * sin).abs() + (h * cos).abs();
            shade_along(onto, f, back, &place(stops, length), |x, y| {
                ((x - w / 2.0) * sin - (y - h / 2.0) * cos) / length + 0.5
            });
        }
        Paint::Gradient(Gradient::Radial {
            center: [cx, cy],
            stops,
        }) => {
            let (cx, cy) = (cx.of(w), cy.of(h));
            // The farthest-corner ellipse has the farthest-side one's shape.
            let (rx, ry) = (
                cx.max(w - cx) * std::f32::consts::SQRT_2,
                cy.max(h - cy) * std::f32::consts::SQRT_2,
            );
            shade_along(onto, f, back, &place(stops, rx), |x, y| {
                let (x, y) = ((x - cx) / rx, (y - cy) / ry);
                (x * x + y * y).sqrt()
            });
        }
        Paint::Color(color) => shade_along(onto, f, back, &[(0.0, *color)], |_, _| 0.0),
        Paint::Image(_) => {}
    }
}

/// Colours every pixel of `onto`, which `back` takes to `f`'s coordinates, as
/// `stops` have it. `along` is how far along them a point of the tile is.
fn shade_along(
    onto: &mut Pixmap,
    f: &Fill,
    back: Matrix,
    stops: &[(f32, Rgba)],
    along: impl Fn(f32, f32) -> f32,
) {
    let (w, h) = (f.tile.width, f.tile.height);
    let steps = Steps::new(stops);
    // How much of a pixel at `v` the tile covers along one axis. An edge the
    // tile shares with its area is left to the area's clip.
    let (ex, ey) = (0.5 * back.a.abs(), 0.5 * back.d.abs());
    let cover = |v: f32, e: f32, size: f32, pitch: f32, start: f32, area: f32, repeats: bool| {
        if repeats && pitch - size < 1e-3 {
            return 1.0;
        }
        if repeats {
            // This copy's end, or the next one's start.
            let soft = |inside: f32| ((inside + e) / (2.0 * e).max(1e-6)).clamp(0.0, 1.0);
            return soft(v).min(soft(size - v)).max(soft(v - pitch));
        }
        let side = |inside: f32, shared: bool| match shared {
            true => f32::from(u8::from(inside >= -e)),
            false => ((inside + e) / (2.0 * e).max(1e-6)).clamp(0.0, 1.0),
        };
        side(v, start.abs() < 1e-3) * side(size - v, (start + size - area).abs() < 1e-3)
    };
    let start = (f.tile.x - f.area.x, f.tile.y - f.area.y);
    let wrap = |v: f32, size: f32, repeats: bool| if repeats { v.rem_euclid(size) } else { v };
    // Where in the tile a point is along each axis, and how covered.
    let across = |x: f32| {
        let x = wrap(x - f.tile.x, f.pitch.0, f.repeat.0);
        (
            x,
            cover(x, ex, w, f.pitch.0, start.0, f.area.width, f.repeat.0),
        )
    };
    let down = |y: f32| {
        let y = wrap(y - f.tile.y, f.pitch.1, f.repeat.1);
        (
            y,
            cover(y, ey, h, f.pitch.1, start.1, f.area.height, f.repeat.1),
        )
    };
    let width = onto.width() as usize;
    let lines = onto.data_mut().as_chunks_mut::<4>().0;
    let lines = lines.chunks_exact_mut(width.max(1)).enumerate();
    let color = |(x, x_covered): (f32, f32), (y, y_covered): (f32, f32)| {
        let covered = x_covered * y_covered;
        (covered > 0.0).then(|| steps.at(along(x, y)).map(|v| byte(v * covered * 255.0)))
    };
    if back.b == 0.0 && back.c == 0.0 {
        let columns: Vec<(f32, f32)> = (0..width)
            .map(|column| across(back.apply((column as f32 + 0.5, 0.0)).0))
            .collect();
        for (row, line) in lines {
            let y = down(back.apply((0.0, row as f32 + 0.5)).1);
            for (p, x) in line.iter_mut().zip(&columns) {
                *p = color(*x, y).unwrap_or(*p);
            }
        }
        return;
    }
    for (row, line) in lines {
        for (column, p) in line.iter_mut().enumerate() {
            let (x, y) = back.apply((column as f32 + 0.5, row as f32 + 0.5));
            *p = color(across(x), down(y)).unwrap_or(*p);
        }
    }
}

/// Where each stop is from 0 to 1 along a gradient `length` px long.
fn place(stops: &[Stop], length: f32) -> Vec<(f32, Rgba)> {
    let mut at: Vec<Option<f32>> = stops
        .iter()
        .map(|s| s.at.map(|l: Len| l.px / length.max(1e-6) + l.pct))
        .collect();
    if let Some(first @ None) = at.first_mut() {
        *first = Some(0.0);
    }
    if let Some(last @ None) = at.last_mut() {
        *last = Some(1.0);
    }
    let mut out: Vec<(f32, Rgba)> = Vec::with_capacity(stops.len());
    for (i, stop) in stops.iter().enumerate() {
        let before = out.last().map_or(f32::NEG_INFINITY, |(p, _)| *p);
        let place = match at.get(i).copied().flatten() {
            Some(p) => p,
            // Spread evenly up to the next one given.
            None => {
                let ahead = at.iter().skip(i).position(Option::is_some).unwrap_or(1);
                let next = at
                    .get(i + ahead)
                    .copied()
                    .flatten()
                    .unwrap_or(1.0)
                    .max(before);
                before + (next - before) / (ahead + 1) as f32
            }
        };
        out.push((place.max(before), stop.color));
    }
    out
}

/// A gradient between its stops.
struct Steps {
    first: Rgba32,
    /// Where each stop is, and its colour and how that changes from there on.
    from: Vec<(f32, Rgba32, Rgba32)>,
}

impl Steps {
    fn new(stops: &[(f32, Rgba)]) -> Steps {
        let pre = |c: Rgba| [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
        let next = stops.iter().skip(1).map(Some).chain([None]);
        let from = stops.iter().zip(next).map(|((at, color), next)| {
            let color = pre(*color);
            let mut change = [0.0; 4];
            if let Some((end, to)) = next.filter(|(end, _)| end > at) {
                for ((c, a), b) in change.iter_mut().zip(color).zip(pre(*to)) {
                    *c = (b - a) / (end - at);
                }
            }
            (*at, color, change)
        });
        Steps {
            first: stops.first().map(|(_, c)| pre(*c)).unwrap_or_default(),
            from: from.collect(),
        }
    }

    /// Premultiplied, each from 0 to 1.
    fn at(&self, t: f32) -> Rgba32 {
        let Some((at, color, change)) = self.from.iter().rev().find(|(at, ..)| *at <= t) else {
            return self.first;
        };
        let mut out = *color;
        for (o, c) in out.iter_mut().zip(change) {
            // Past the last stop, however far, nothing changes.
            *o += c * (t - at).min(1e6);
        }
        out
    }
}

fn filter(mut pixmap: Pixmap, f: Filter, grid: Grid) -> Option<Pixmap> {
    let gray = |k: f32, r: f32, g: f32, b: f32| {
        // k is how much of the colour is left.
        [
            [r + (1.0 - r) * k, g - g * k, b - b * k],
            [r - r * k, g + (1.0 - g) * k, b - b * k],
            [r - r * k, g - g * k, b + (1.0 - b) * k],
        ]
    };
    match f {
        Filter::Blur(sigma) => blur(&mut pixmap, sigma * grid.sx, sigma * grid.sy),
        Filter::Shadow {
            x,
            y,
            blur: sigma,
            color,
        } => {
            let mut shadow = Pixmap::new(pixmap.width(), pixmap.height())?;
            for (s, p) in shadow
                .data_mut()
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(pixmap.data().as_chunks::<4>().0)
            {
                let a = f32::from(p[3]) * color.a;
                *s = [color.r * a, color.g * a, color.b * a, a].map(|v| (v + 0.5) as u8);
            }
            blur(&mut shadow, sigma * grid.sx, sigma * grid.sy);
            let mut out = Pixmap::new(pixmap.width(), pixmap.height())?;
            let page = Polygon::from(Rect::sized(grid.width as f32, grid.height as f32));
            let plain = Look {
                opacity: 1.0,
                blend: BlendMode::SourceOver,
            };
            draw(
                &mut out,
                shadow.as_ref(),
                Matrix::translate(x * grid.sx, y * grid.sy),
                &page,
                plain,
            );
            draw(&mut out, pixmap.as_ref(), Matrix::IDENTITY, &page, plain);
            return Some(out);
        }
        Filter::Grayscale(v) => recolor(&mut pixmap, gray(1.0 - v, 0.2126, 0.7152, 0.0722), 0.0),
        Filter::Saturate(v) => recolor(&mut pixmap, gray(v, 0.213, 0.715, 0.072), 0.0),
        Filter::Sepia(v) => {
            let k = 1.0 - v;
            let to = [
                [0.393, 0.769, 0.189],
                [0.349, 0.686, 0.168],
                [0.272, 0.534, 0.131],
            ];
            let one = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            let mut m = to;
            for (row, one) in m.iter_mut().zip(one) {
                for (c, one) in row.iter_mut().zip(one) {
                    *c += (one - *c) * k;
                }
            }
            recolor(&mut pixmap, m, 0.0);
        }
        Filter::HueRotate(degrees) => {
            let (s, c) = degrees.to_radians().sin_cos();
            let m = [
                [
                    0.213 + c * 0.787 - s * 0.213,
                    0.715 - c * 0.715 - s * 0.715,
                    0.072 - c * 0.072 + s * 0.928,
                ],
                [
                    0.213 - c * 0.213 + s * 0.143,
                    0.715 + c * 0.285 + s * 0.140,
                    0.072 - c * 0.072 - s * 0.283,
                ],
                [
                    0.213 - c * 0.213 - s * 0.787,
                    0.715 - c * 0.715 + s * 0.715,
                    0.072 + c * 0.928 + s * 0.072,
                ],
            ];
            recolor(&mut pixmap, m, 0.0);
        }
        Filter::Brightness(v) => recolor(&mut pixmap, diagonal(v), 0.0),
        Filter::Contrast(v) => recolor(&mut pixmap, diagonal(v), 0.5 - 0.5 * v),
        Filter::Invert(v) => recolor(&mut pixmap, diagonal(1.0 - 2.0 * v), v),
        Filter::Opacity(v) => {
            for c in pixmap.data_mut() {
                *c = (f32::from(*c) * v + 0.5) as u8;
            }
        }
    }
    Some(pixmap)
}

fn diagonal(v: f32) -> [[f32; 3]; 3] {
    [[v, 0.0, 0.0], [0.0, v, 0.0], [0.0, 0.0, v]]
}

/// Each colour through a matrix, plus `add`.
fn recolor(pixmap: &mut Pixmap, m: [[f32; 3]; 3], add: f32) {
    let [x, y, z] = m;
    // By channel read, what it adds to each written; alpha is left alone.
    let from_r = [x[0], y[0], z[0], 0.0];
    let from_g = [x[1], y[1], z[1], 0.0];
    let from_b = [x[2], y[2], z[2], 0.0];
    let from_a = [add, add, add, 1.0];
    for p in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let [r, g, b, a] = p.map(f32::from);
        // What's multiplied by alpha goes from 0 to alpha.
        let mut out = [0.0f32; 4];
        for (i, o) in out.iter_mut().enumerate() {
            let of = |m: &[f32; 4]| m.get(i).copied().unwrap_or_default();
            *o = of(&from_r) * r + of(&from_g) * g + of(&from_b) * b + of(&from_a) * a;
        }
        // Halves go up.
        *p = out.map(|v| byte(v.max(0.0).min(a) + 1e-3));
    }
}

/// A Gaussian blur, one way and then the other.
fn blur(pixmap: &mut Pixmap, sigma_x: f32, sigma_y: f32) {
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let across = blur_rows(pixmap.data(), width, height, sigma_x);
    // Each pass turns the picture on its side.
    let down = blur_rows(&across, height, width, sigma_y);
    pixmap.data_mut().copy_from_slice(&down);
}

/// `data` blurred along its rows, and turned on its side.
fn blur_rows(data: &[u8], width: usize, height: usize, sigma: f32) -> Vec<u8> {
    let mut out = vec![[0u8; 4]; width * height];
    let mut line = vec![[0f32; 4]; width];
    let mut blurred = line.clone();
    let blur_line: &mut dyn FnMut(&mut Vec<Rgba32>, &mut Vec<Rgba32>) = match sigma {
        s if s < 0.01 => &mut |line, out| std::mem::swap(line, out),
        s if s < WIDE_BLUR => &mut gaussian(s),
        s => &mut averages(s),
    };
    for (row, from) in data
        .as_chunks::<4>()
        .0
        .chunks_exact(width.max(1))
        .enumerate()
    {
        if from.iter().all(|p| *p == [0; 4]) {
            continue;
        }
        for (to, from) in line.iter_mut().zip(from) {
            *to = from.map(f32::from);
        }
        blur_line(&mut line, &mut blurred);
        for (column, p) in blurred.iter().enumerate() {
            if let Some(to) = out.get_mut(column * height + row) {
                *to = p.map(byte);
            }
        }
    }
    out.into_flattened()
}

type Rgba32 = [f32; 4];

/// Blurs a line into another.
fn gaussian(sigma: f32) -> impl FnMut(&mut Vec<Rgba32>, &mut Vec<Rgba32>) {
    let reach = (3.0 * sigma).ceil() as usize;
    let weight = |i: usize| (-(i as f32 - reach as f32).powi(2) / (2.0 * sigma * sigma)).exp();
    let mut kernel: Vec<f32> = (0..=2 * reach).map(weight).collect();
    let total: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= total);
    let half: Vec<f32> = kernel.iter().take(reach).copied().collect();
    let middle = kernel.get(reach).copied().unwrap_or(1.0);
    let mut padded = Vec::new();
    move |line, out| {
        padded.clear();
        padded.resize(line.len() + 2 * reach, [0.0; 4]);
        for (to, from) in padded.iter_mut().skip(reach).zip(line.iter()) {
            *to = *from;
        }
        // A weight at a time, so that no sum waits for the one before; those
        // as far back as ahead are the same.
        let out = out.as_flattened_mut();
        let from = |i: usize| padded.get(i..).unwrap_or_default().as_flattened();
        for (to, v) in out.iter_mut().zip(from(reach)) {
            *to = middle * v;
        }
        for (i, k) in half.iter().enumerate() {
            for ((to, a), b) in out.iter_mut().zip(from(i)).zip(from(2 * reach - i)) {
                *to += k * (a + b);
            }
        }
    }
}

/// Averages a line over three windows in turn, the last into `out`; near
/// enough a Gaussian, as the filter effects specification has it.
fn averages(sigma: f32) -> impl FnMut(&mut Vec<Rgba32>, &mut Vec<Rgba32>) {
    let size = ((sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5) as usize).max(1);
    // How far each window reaches back and ahead.
    let half = size / 2;
    let windows = match size % 2 {
        1 => [(half, half); 3],
        _ => [(half, half - 1), (half - 1, half), (half, half)],
    };
    move |line, out| {
        for (back, ahead) in windows {
            // From zeros again each line, so no error builds up between lines.
            let mut sum = [0f64; 4];
            let add = |sum: &mut [f64; 4], p: Option<&Rgba32>, sign: f64| {
                for (s, v) in sum.iter_mut().zip(p.copied().unwrap_or_default()) {
                    *s += sign * f64::from(v);
                }
            };
            line.iter()
                .take(ahead)
                .for_each(|p| add(&mut sum, Some(p), 1.0));
            for (i, to) in out.iter_mut().enumerate() {
                add(&mut sum, line.get(i + ahead), 1.0);
                if let Some(gone) = i.checked_sub(back + 1) {
                    add(&mut sum, line.get(gone), -1.0);
                }
                *to = sum.map(|s| (s / (back + ahead + 1) as f64).max(0.0) as f32);
            }
            std::mem::swap(line, out);
        }
        std::mem::swap(line, out);
    }
}

#[cfg(test)]
#[path = "raster_test.rs"]
mod tests;
