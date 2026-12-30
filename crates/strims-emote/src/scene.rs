// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Styled boxes laid out, and what they paint, in order.

use tiny_skia::BlendMode;

use crate::Glyphs;
use crate::anim::Ms;
use crate::geom::{Matrix, Polygon, Rect, about, fitted, flatten};
use crate::image::Image;
use crate::style::{Style, nth};
use crate::value::{
    Cast, Corners, Filter, Gradient, Len, LineHeight, Outline, Picture, Repeat, Rgba, Size, Visible,
};

/// The most copies of an image drawn one by one to fill a box.
const MAX_TILES: usize = 64;

/// Something to paint, in its parent's coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub matrix: Matrix,
    /// In the parent's coordinates.
    pub clip: Option<Polygon>,
    pub opacity: f32,
    pub blend: BlendMode,
    /// Whether the matrix is one of an animation in progress.
    pub moving: bool,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// An image filling a rectangle.
    Image(Image, Rect),
    /// Fills from the bottom up.
    Fills(Vec<Fill>),
    Shadow(Shadow),
    Group(Group),
}

/// A box's shadow.
#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub shape: Polygon,
    /// The box, under which it isn't seen.
    pub hole: Polygon,
    /// Its standard deviation.
    pub blur: f32,
    pub color: Rgba,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub items: Vec<Item>,
    pub filter: Vec<Filter>,
    pub mask: Option<Mask>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    /// Nothing outside this shows.
    pub area: Rect,
    /// Each with an alpha; together they cover what shows.
    pub fills: Vec<Fill>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    /// What's painted.
    pub area: Rect,
    /// One copy, which ways it repeats, and from one copy to the next.
    pub tile: Rect,
    pub repeat: (bool, bool),
    pub pitch: (f32, f32),
    pub blend: BlendMode,
    pub paint: Paint,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Rgba),
    Image(Image),
    Gradient(Gradient),
}

impl Item {
    fn new(kind: Kind) -> Item {
        Item {
            matrix: Matrix::IDENTITY,
            clip: None,
            opacity: 1.0,
            blend: BlendMode::SourceOver,
            moving: false,
            kind,
        }
    }
}

impl Group {
    /// Whether this can't be painted straight onto what's under it.
    pub fn is_apart(&self) -> bool {
        !self.filter.is_empty()
            || self.mask.is_some()
            || self.items.iter().any(|i| i.blend != BlendMode::SourceOver)
    }
}

/// A styled box; `moving` while an animation moves it.
pub struct Boxed {
    pub style: Style,
    pub moving: bool,
}

/// An element and its pseudo-elements.
pub struct Node {
    pub own: Boxed,
    pub before: Option<Boxed>,
    pub after: Option<Boxed>,
}

/// An element's box, relative to its parent's.
#[derive(Clone, Copy, Debug, Default)]
pub struct Placed {
    pub rect: Rect,
    /// Its margin box's size.
    pub outer: (f32, f32),
}

/// Lays out elements nested one in the next, outermost first.
pub fn layout<'a>(styles: impl DoubleEndedIterator<Item = &'a Style>) -> Vec<Placed> {
    let mut out: Vec<(Placed, &Style)> = Vec::new();
    // The margin box of the element inside, if it takes up room.
    let mut inner = (0.0, 0.0);
    for s in styles.rev() {
        let (left, right) = (s.padding_left.of(0.0), s.padding_right.of(0.0));
        let (top, bottom) = (s.padding_top.of(0.0), s.padding_bottom.of(0.0));
        // A percentage of a parent that shrinks to fit is as good as auto.
        let fixed = |l: Option<Len>, padding: f32| {
            l.filter(|l| l.pct == 0.0).map(|l| {
                if s.border_box {
                    l.px.max(padding)
                } else {
                    l.px.max(0.0) + padding
                }
            })
        };
        let least = s.min_width.px + if s.border_box { 0.0 } else { left + right };
        let width = fixed(s.width, left + right)
            .unwrap_or(inner.0 + left + right)
            .max(least);
        let height = fixed(s.height, top + bottom).unwrap_or(inner.1 + top + bottom);
        let outer = (
            (width + s.margin_left.of(0.0) + s.margin_right.of(0.0)).max(0.0),
            (height + s.margin_top.of(0.0) + s.margin_bottom.of(0.0)).max(0.0),
        );
        out.push((
            Placed {
                rect: Rect::sized(width, height),
                outer,
            },
            s,
        ));
        inner = if s.absolute { (0.0, 0.0) } else { outer };
    }
    out.reverse();
    let mut parent: Option<(Rect, &Style)> = None;
    out.into_iter()
        .map(|(mut p, s)| {
            let (margin_x, margin_y) = (s.margin_left.of(0.0), s.margin_top.of(0.0));
            let nudge = |near: Option<Len>, far: Option<Len>, base: f32| {
                near.map(|l| l.of(base))
                    .or(far.map(|l| -l.of(base)))
                    .unwrap_or(0.0)
            };
            (p.rect.x, p.rect.y) = match parent {
                Some((within, _)) if s.absolute => inset(s, within, p.rect.width, p.rect.height),
                Some((within, ps)) => (
                    ps.padding_left.of(0.0) + nudge(s.left, s.right, within.width),
                    ps.padding_top.of(0.0) + nudge(s.top, s.bottom, within.height),
                ),
                None if s.absolute => (0.0, 0.0),
                // The line's size, which percentages are of, isn't known.
                None => (nudge(s.left, s.right, 0.0), nudge(s.top, s.bottom, 0.0)),
            };
            p.rect.x += margin_x;
            p.rect.y += margin_y;
            parent = Some((p.rect, s));
            p
        })
        .collect()
}

/// Where in `within` an absolutely positioned box goes.
fn inset(s: &Style, within: Rect, width: f32, height: f32) -> (f32, f32) {
    let place = |near: Option<Len>, far: Option<Len>, base: f32, size: f32| match (near, far) {
        (Some(near), _) => near.of(base),
        (None, Some(far)) => base - far.of(base) - size,
        (None, None) => 0.0,
    };
    (
        place(s.left, s.right, within.width, width),
        place(s.top, s.bottom, within.height, height),
    )
}

/// Text on one line: its image, where that goes in the line's box, and the
/// box's size.
struct Line {
    image: Option<(Image, Rect)>,
    width: f32,
    height: f32,
}

fn line(s: &Style, glyphs: &mut dyn Glyphs) -> Line {
    let metrics = glyphs.line(s.font_size);
    let content = metrics.ascent + metrics.descent;
    let height = match s.line_height {
        LineHeight::Normal => content,
        LineHeight::Times(n) => n * s.font_size,
        LineHeight::Px(v) => v,
    };
    let text = s.content.as_deref().unwrap_or_default();
    let glyph = if text.is_empty() {
        None
    } else {
        glyphs.text(text, s.font_size)
    };
    let Some(glyph) = glyph else {
        return Line {
            image: None,
            width: 0.0,
            height: if text.is_empty() { 0.0 } else { height },
        };
    };
    let baseline = (height - content) / 2.0 + metrics.ascent;
    let rect = Rect {
        x: glyph.left,
        y: baseline - glyph.top,
        width: glyph.width,
        height: glyph.height,
    };
    Line {
        image: Some((glyph.image, rect)),
        width: glyph.advance,
        height,
    }
}

/// How pictures are looked at.
#[derive(Clone, Copy)]
pub struct View {
    /// Device px to a CSS px.
    pub scale: f32,
    /// What animated images are shown at.
    pub time: Ms,
}

/// What a scene is painted with.
pub struct Painter<'a> {
    pub nodes: &'a [Node],
    pub placed: &'a [Placed],
    pub view: View,
    pub glyphs: &'a mut dyn Glyphs,
}

/// Items with their z-index, in tree order.
type Pile = Vec<(i32, Item)>;

struct Inside<'a> {
    matrix: Matrix,
    clip: Option<&'a Polygon>,
    moving: bool,
}

fn meet(a: Option<&Polygon>, b: Option<Polygon>) -> Option<Polygon> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.meet(&b)),
        (a, b) => b.or_else(|| a.cloned()),
    }
}

impl Painter<'_> {
    /// Everything the elements paint, in the outermost's margin box.
    pub fn scene(&mut self) -> Group {
        let mut pile = Pile::new();
        self.element(
            0,
            &Inside {
                matrix: Matrix::IDENTITY,
                clip: None,
                moving: false,
            },
            &mut pile,
        );
        Group {
            items: sorted(pile),
            ..Group::default()
        }
    }

    fn element(&mut self, i: usize, into: &Inside<'_>, pile: &mut Pile) {
        let (Some(node), Some(placed)) = (self.nodes.get(i), self.placed.get(i)) else {
            return;
        };
        let rect = placed.rect;
        self.boxed(
            &node.own,
            rect,
            None,
            into,
            pile,
            &mut |painter, inside, pile| {
                let pseudo = |painter: &mut Self, b: &Option<Boxed>, pile: &mut Pile| {
                    // Only positioned ones are drawn: the others would take part
                    // in the line.
                    let Some(b) = b
                        .as_ref()
                        .filter(|b| b.style.absolute && b.style.content.is_some())
                    else {
                        return;
                    };
                    let s = &b.style;
                    let line = line(s, painter.glyphs);
                    let (pad_x, pad_y) = (
                        s.padding_left.of(0.0) + s.padding_right.of(0.0),
                        s.padding_top.of(0.0) + s.padding_bottom.of(0.0),
                    );
                    let extra = |padding: f32| if s.border_box { 0.0 } else { padding };
                    let size = |given: Option<Len>,
                                near: Option<Len>,
                                far: Option<Len>,
                                base: f32,
                                text: f32,
                                padding: f32| {
                        match (given, near, far) {
                            (Some(l), ..) => l.of(base) + extra(padding),
                            (None, Some(near), Some(far)) => base - near.of(base) - far.of(base),
                            _ => text + padding,
                        }
                    };
                    let width = size(s.width, s.left, s.right, rect.width, line.width, pad_x)
                        .max(s.min_width.of(rect.width) + extra(pad_x));
                    let height = size(s.height, s.top, s.bottom, rect.height, line.height, pad_y);
                    let (x, y) = inset(s, rect, width, height);
                    let at = Rect {
                        x: x + s.margin_left.of(rect.width),
                        y: y + s.margin_top.of(rect.width),
                        width,
                        height,
                    };
                    painter.boxed(b, at, line.image, inside, pile, &mut |_, _, _| {});
                };
                pseudo(painter, &node.before, pile);
                painter.element(i + 1, inside, pile);
                pseudo(painter, &node.after, pile);
            },
        );
    }

    /// A box at `rect` in its parent, with the text on it and what `children`
    /// adds inside it.
    fn boxed(
        &mut self,
        b: &Boxed,
        rect: Rect,
        text: Option<(Image, Rect)>,
        into: &Inside<'_>,
        pile: &mut Pile,
        children: &mut dyn FnMut(&mut Self, &Inside<'_>, &mut Pile),
    ) {
        let s = &b.style;
        let own = Rect::sized(rect.width, rect.height);
        let turned = about(
            flatten(&s.transform, own.width, own.height),
            s.transform_origin,
            own.width,
            own.height,
        );
        let matrix = into.matrix.of(Matrix::translate(rect.x, rect.y)).of(turned);
        let moving = into.moving || b.moving;
        let edge = edge(own, s.border_radius);
        let mut painted: Vec<Item> = Vec::new();
        if s.visibility == Visible(true) {
            painted = shadows(s, own, &edge);
            painted.extend(backgrounds(s, own, self.view).into_iter().map(|mut item| {
                if s.border_radius != Corners::default() {
                    item.clip = meet(item.clip.as_ref(), Some(edge.clone()));
                }
                item
            }));
            if let Some((image, mut at)) = text {
                (at.x, at.y) = (at.x + s.padding_left.of(0.0), at.y + s.padding_top.of(0.0));
                painted.push(Item::new(Kind::Image(image, at)));
            }
        }
        let inner_clip = s.clipped.then(|| edge.clone());
        let shape = outline(&s.clip_path, own);
        let z = s.z_index.unwrap_or(0);
        let stacks = s.z_index.is_some()
            || s.opacity < 1.0
            || s.isolated
            || s.blend != BlendMode::SourceOver
            || !(s.transform.is_empty()
                && s.filter.is_empty()
                && s.clip_path == Outline::None
                && s.mask_image.is_empty())
            || b.moving;
        if !stacks {
            for mut item in painted {
                item.matrix = matrix.of(item.matrix);
                item.clip = meet(into.clip, item.clip.map(|c| c.map(matrix)));
                item.moving |= moving;
                pile.push((z, item));
            }
            let clip = meet(into.clip, inner_clip.map(|c| c.map(matrix)));
            children(
                self,
                &Inside {
                    matrix,
                    clip: clip.as_ref(),
                    moving,
                },
                pile,
            );
            return;
        }
        if s.opacity <= 0.0 {
            return;
        }
        let mut inside = Pile::new();
        children(
            self,
            &Inside {
                matrix: Matrix::IDENTITY,
                clip: inner_clip.as_ref(),
                moving: false,
            },
            &mut inside,
        );
        painted.extend(sorted(inside));
        if painted.is_empty() {
            return;
        }
        let mask = s
            .mask_image
            .iter()
            .any(|p| *p != Picture::None)
            .then(|| Mask {
                area: own,
                fills: fills(
                    &s.mask_image,
                    (&s.mask_x, &s.mask_y),
                    &s.mask_size,
                    &s.mask_repeat,
                    &[],
                    own,
                    self.view,
                ),
            });
        pile.push((
            z,
            Item {
                matrix,
                clip: meet(into.clip, shape.map(|p| p.map(matrix))),
                opacity: s.opacity,
                blend: s.blend,
                moving,
                kind: Kind::Group(Group {
                    items: painted,
                    filter: s.filter.clone(),
                    mask,
                }),
            },
        ));
    }
}

/// A box's radii in px.
fn radii(corners: Corners, area: Rect) -> [(f32, f32); 4] {
    corners
        .0
        .map(|[x, y]| (x.of(area.width).max(0.0), y.of(area.height).max(0.0)))
}

fn edge(area: Rect, corners: Corners) -> Polygon {
    match corners == Corners::default() {
        true => area.into(),
        false => Polygon::rounded(area, radii(corners, area)),
    }
}

fn outline(clip: &Outline, area: Rect) -> Option<Polygon> {
    let (width, height) = (area.width, area.height);
    match clip {
        Outline::None => None,
        Outline::Polygon(points) => Some(Polygon(
            points
                .iter()
                .map(|[x, y]| (x.of(width), y.of(height)))
                .collect(),
        )),
        Outline::Inset([top, right, bottom, left], corners) => {
            // Sides that pass each other meet instead.
            let pair = |near: Len, far: Len, side: f32| {
                let (near, far) = (near.of(side), far.of(side));
                let k = if near + far > side {
                    side / (near + far)
                } else {
                    1.0
                };
                (near * k, side - far * k)
            };
            let (x, y) = (pair(*left, *right, width), pair(*top, *bottom, height));
            let inside = Rect::between(x.0, y.0, x.1, y.1);
            Some(Polygon::rounded(inside, radii(*corners, area)))
        }
    }
}

/// What `s` casts from a box at `area`, whose edge is `edge`, the first shadow
/// on top.
fn shadows(s: &Style, area: Rect, edge: &Polygon) -> Vec<Item> {
    let radii = fitted(area, radii(s.border_radius, area));
    // Under a solid box the shadow goes on a little, so no seam shows.
    let hole = match s.background_color.a >= 1.0 && area.width > 2.0 && area.height > 2.0 {
        true => Polygon::rounded(
            area.grow(-1.0),
            radii.map(|(x, y)| ((x - 1.0).max(0.0), (y - 1.0).max(0.0))),
        ),
        false => edge.clone(),
    };
    let shadow = |c: &Cast| {
        let grown = Rect {
            x: area.x + c.x,
            y: area.y + c.y,
            ..area
        }
        .grow(c.spread);
        if grown.is_empty() || c.color.a <= 0.0 {
            return None;
        }
        // Corners near square stay so however far the shadow spreads.
        let round = |r: f32| {
            let near = r / c.spread.max(1e-6);
            let k = match near < 1.0 {
                true => 1.0 + (near - 1.0).powi(3),
                false => 1.0,
            };
            (r + c.spread * k).max(0.0)
        };
        Some(Item::new(Kind::Shadow(Shadow {
            shape: Polygon::rounded(grown, radii.map(|(x, y)| (round(x), round(y)))),
            hole: hole.clone(),
            blur: c.blur,
            color: c.color,
        })))
    };
    s.box_shadow.iter().rev().filter_map(shadow).collect()
}

fn sorted(mut pile: Pile) -> Vec<Item> {
    pile.sort_by_key(|(z, _)| *z);
    pile.into_iter().map(|(_, item)| item).collect()
}

/// The fills of a list of backgrounds or masks on `area`, bottom one first.
fn fills(
    images: &[Picture],
    (xs, ys): (&[Len], &[Len]),
    sizes: &[Size],
    repeats: &[(Repeat, Repeat)],
    blends: &[BlendMode],
    area: Rect,
    view: View,
) -> Vec<Fill> {
    let mut out = Vec::new();
    for (i, picture) in images.iter().enumerate() {
        let (paint, natural) = match picture {
            Picture::None => continue,
            Picture::Gradient(g) => (Paint::Gradient(g.clone()), None),
            Picture::Images(set) => {
                let Some((image, w, h)) = set.pick(view.scale) else {
                    continue;
                };
                (Paint::Image(image.at(view.time)), Some((w, h)))
            }
        };
        let (width, height) = match (nth(sizes, i).unwrap_or(Size::Given([None; 2])), natural) {
            (Size::Given([w, h]), None) => (
                w.map_or(area.width, |l| l.of(area.width)),
                h.map_or(area.height, |l| l.of(area.height)),
            ),
            (Size::Cover | Size::Contain, None) => (area.width, area.height),
            (Size::Given([w, h]), Some((nw, nh))) => {
                match (w.map(|l| l.of(area.width)), h.map(|l| l.of(area.height))) {
                    (None, None) => (nw, nh),
                    (Some(w), None) => (w, w * nh / nw),
                    (None, Some(h)) => (h * nw / nh, h),
                    (Some(w), Some(h)) => (w, h),
                }
            }
            (fit, Some((nw, nh))) => {
                let (x, y) = (area.width / nw, area.height / nh);
                let k = if fit == Size::Cover {
                    x.max(y)
                } else {
                    x.min(y)
                };
                (nw * k, nh * k)
            }
        };
        if !(width > 0.0 && height > 0.0) || area.is_empty() {
            continue;
        }
        // Where copies start, whether there are more, and how far apart.
        let along = |repeat: Repeat, at: Option<Len>, side: f32, size: f32| {
            let copies = (side / size + 1e-3).floor();
            match repeat {
                Repeat::Space if copies >= 2.0 => (0.0, true, (side - size) / (copies - 1.0)),
                _ => (
                    at.unwrap_or(Len::ZERO).of(side - size),
                    repeat == Repeat::Yes,
                    size,
                ),
            }
        };
        let (across, down) = nth(repeats, i).unwrap_or((Repeat::Yes, Repeat::Yes));
        let (x, more_x, pitch_x) = along(across, nth(xs, i), area.width, width);
        let (y, more_y, pitch_y) = along(down, nth(ys, i), area.height, height);
        let tile = Rect {
            x: area.x + x,
            y: area.y + y,
            width,
            height,
        };
        out.push(Fill {
            area,
            tile,
            repeat: (more_x, more_y),
            pitch: (pitch_x, pitch_y),
            blend: nth(blends, i).unwrap_or(BlendMode::SourceOver),
            paint,
        });
    }
    out.reverse();
    out
}

fn backgrounds(s: &Style, area: Rect, view: View) -> Vec<Item> {
    let mut all = fills(
        &s.background_image,
        (&s.background_x, &s.background_y),
        &s.background_size,
        &s.background_repeat,
        &s.background_blend,
        area,
        view,
    );
    if s.background_color.a > 0.0 && !area.is_empty() {
        let paint = Paint::Color(s.background_color);
        all.insert(
            0,
            Fill {
                area,
                tile: area,
                repeat: (false, false),
                pitch: (area.width, area.height),
                blend: BlendMode::SourceOver,
                paint,
            },
        );
    }
    plain(&all, area).unwrap_or_else(|| vec![Item::new(Kind::Fills(all))])
}

/// `fills` as the images they are, if that's all they are.
fn plain(fills: &[Fill], area: Rect) -> Option<Vec<Item>> {
    let mut out = Vec::new();
    for fill in fills {
        let Fill {
            paint: Paint::Image(image),
            blend: BlendMode::SourceOver,
            ..
        } = fill
        else {
            return None;
        };
        for tile in tiles(fill) {
            if out.len() >= MAX_TILES {
                return None;
            }
            let inside = Polygon::from(area).contains(&tile.into());
            let clip = (!inside).then(|| area.into());
            out.push(Item {
                clip,
                ..Item::new(Kind::Image(image.clone(), tile))
            });
        }
    }
    Some(out)
}

/// The copies of a fill's tile that show.
pub fn tiles(fill: &Fill) -> impl Iterator<Item = Rect> + '_ {
    let Fill {
        area,
        tile,
        repeat,
        pitch,
        ..
    } = fill;
    let span = |repeats: bool, start: f32, size: f32, pitch: f32, from: f32, to: f32| {
        // Within a thousandth of a px is not showing.
        let (from, to) = (from + 1e-3, to - 1e-3);
        match repeats {
            true => {
                (((from - start - size) / pitch).floor() as i32).saturating_add(1)
                    ..((to - start) / pitch).ceil() as i32
            }
            false => 0..i32::from(start < to && start + size > from),
        }
    };
    let xs = span(repeat.0, tile.x, tile.width, pitch.0, area.x, area.right());
    let ys = span(
        repeat.1,
        tile.y,
        tile.height,
        pitch.1,
        area.y,
        area.bottom(),
    );
    ys.flat_map(move |j| {
        xs.clone().map(move |i| Rect {
            x: tile.x + i as f32 * pitch.0,
            y: tile.y + j as f32 * pitch.1,
            ..*tile
        })
    })
}
