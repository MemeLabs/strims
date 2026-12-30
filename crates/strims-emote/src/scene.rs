// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Styled boxes laid out, and what they paint, in order.

use tiny_skia::BlendMode;

use crate::Glyphs;
use crate::anim::Ms;
use crate::geom::{Matrix, Polygon, Rect, about, flatten};
use crate::image::Image;
use crate::style::{Style, nth};
use crate::value::{Filter, Gradient, Len, LineHeight, Picture, Rgba, Size, Visible};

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
    Group(Group),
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
    /// One copy, and which ways it repeats.
    pub tile: Rect,
    pub repeat: (bool, bool),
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
            if let Some((within, ps)) = parent {
                (p.rect.x, p.rect.y) = if s.absolute {
                    inset(s, within, p.rect.width, p.rect.height)
                } else {
                    let nudge = |near: Option<Len>, far: Option<Len>, base: f32| {
                        near.map(|l| l.of(base))
                            .or(far.map(|l| -l.of(base)))
                            .unwrap_or(0.0)
                    };
                    (
                        ps.padding_left.of(0.0) + nudge(s.left, s.right, within.width),
                        ps.padding_top.of(0.0) + nudge(s.top, s.bottom, within.height),
                    )
                };
            }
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
        let mut painted: Vec<Item> = Vec::new();
        if s.visibility == Visible(true) {
            painted = backgrounds(s, own, self.view);
            if let Some((image, mut at)) = text {
                (at.x, at.y) = (at.x + s.padding_left.of(0.0), at.y + s.padding_top.of(0.0));
                painted.push(Item::new(Kind::Image(image, at)));
            }
        }
        let inner_clip = s.clipped.then(|| Polygon::from(own));
        let shape = (!s.clip_path.0.is_empty()).then(|| {
            Polygon(
                s.clip_path
                    .0
                    .iter()
                    .map(|[x, y]| (x.of(own.width), y.of(own.height)))
                    .collect(),
            )
        });
        let z = s.z_index.unwrap_or(0);
        let stacks = s.z_index.is_some()
            || s.opacity < 1.0
            || s.isolated
            || s.blend != BlendMode::SourceOver
            || !(s.transform.is_empty()
                && s.filter.is_empty()
                && s.clip_path.0.is_empty()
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
                    &s.mask_position,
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

fn sorted(mut pile: Pile) -> Vec<Item> {
    pile.sort_by_key(|(z, _)| *z);
    pile.into_iter().map(|(_, item)| item).collect()
}

/// The fills of a list of backgrounds or masks on `area`, bottom one first.
fn fills(
    images: &[Picture],
    positions: &[[Len; 2]],
    sizes: &[Size],
    repeats: &[(bool, bool)],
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
        let [x, y] = nth(positions, i).unwrap_or([Len::ZERO; 2]);
        let tile = Rect {
            x: area.x + x.of(area.width - width),
            y: area.y + y.of(area.height - height),
            width,
            height,
        };
        if tile.is_empty() || area.is_empty() {
            continue;
        }
        let repeat = nth(repeats, i).unwrap_or((true, true));
        out.push(Fill {
            area,
            tile,
            repeat,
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
        &s.background_position,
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
        area, tile, repeat, ..
    } = fill;
    let span = |repeats: bool, start: f32, size: f32, from: f32, to: f32| {
        // Within a thousandth of a px is not showing.
        let (from, to) = (from + 1e-3, to - 1e-3);
        match repeats {
            true => ((from - start) / size).floor() as i32..((to - start) / size).ceil() as i32,
            false => 0..i32::from(start < to && start + size > from),
        }
    };
    let xs = span(repeat.0, tile.x, tile.width, area.x, area.right());
    let ys = span(repeat.1, tile.y, tile.height, area.y, area.bottom());
    ys.flat_map(move |j| {
        xs.clone().map(move |i| Rect {
            x: tile.x + i as f32 * tile.width,
            y: tile.y + j as f32 * tile.height,
            ..*tile
        })
    })
}
