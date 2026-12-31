// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What an SVG would take to draw. A small file can use its parts many times
//! over, so this follows `resvg::render` through every use of each.

use resvg::tiny_skia::{NonZeroRect, Rect, Transform};
use resvg::usvg::filter::Filter;
use resvg::usvg::filtra_types::Primitive;
use resvg::usvg::{BaseGradient, ClipPath, Group, Mask, Node, Paint, Path, Pattern};

/// For a node by itself, however little it paints.
const NODE: f32 = 64.0;
/// Rows of samples to a pixel that a path's edges cross.
const EDGE: f32 = 4.0;
/// Edges a stroke's segment or dash has.
const STROKE: f32 = 8.0;
/// The renderer's own most dashes to a path.
const MAX_DASHES: f32 = 1e6;
/// To a stop of a gradient mixed as linear light, which the renderer adds more to.
const LINEAR_STOPS: f32 = 4.0;
/// For a filter's step, to a pixel; noise has up to 24 octaves.
const FILTER: f32 = 4.0;
const NOISE: f32 = 64.0;
/// A layer's own passes: clearing it, and putting it on what's under it.
const LAYER: f32 = 2.0;
/// How far around the picture a filter's layer goes, in pictures.
const FILTER_REACH: f32 = 5.0;

/// Whether drawing `root` takes at most `budget`, in about pixels painted.
pub(crate) fn is_within(root: &Group, scale: Transform, size: (u32, u32), budget: f32) -> bool {
    let size = (size.0 as f32, size.1 as f32);
    let mut cost = Cost { left: budget, size };
    let target = Target {
        size,
        in_clip: false,
    };
    cost.children(root, scale, target).is_some()
}

/// What's drawn onto.
#[derive(Clone, Copy)]
struct Target {
    size: (f32, f32),
    /// Layers in a clip path are as large as what it clips.
    in_clip: bool,
}

impl Target {
    fn area(self) -> f32 {
        self.size.0 * self.size.1
    }

    /// The size of the part of it that `rect` could cover.
    fn part(self, rect: Rect) -> (f32, f32) {
        let side = |of: f32, most: f32| (of + 4.0).min(most);
        (
            side(rect.width(), self.size.0),
            side(rect.height(), self.size.1),
        )
    }
}

struct Cost {
    left: f32,
    /// The whole picture's.
    size: (f32, f32),
}

/// None once there's nothing left to spend, which ends the walk.
type Spent = Option<()>;

impl Cost {
    fn spend(&mut self, cost: f32) -> Spent {
        self.left -= cost;
        // Nor is what isn't a number.
        (self.left >= 0.0).then_some(())
    }

    fn children(&mut self, group: &Group, at: Transform, onto: Target) -> Spent {
        for node in group.children() {
            self.spend(NODE)?;
            match node {
                Node::Group(group) => self.group(group, at, onto)?,
                Node::Path(path) => self.path(path, at, onto)?,
                Node::Image(_) | Node::Text(_) => {}
            }
        }
        Some(())
    }

    fn group(&mut self, group: &Group, at: Transform, onto: Target) -> Spent {
        let at = at.pre_concat(group.transform());
        if !group.should_isolate() {
            return self.children(group, at, onto);
        }
        let Some(rect) = covered(group.layer_bounding_box().map(|r| r.to_rect()), at) else {
            return Some(());
        };
        let size = match (onto.in_clip, group.filters().is_empty()) {
            (true, _) => onto.size,
            (false, true) => onto.part(rect),
            (false, false) => Target {
                size: (self.size.0 * FILTER_REACH, self.size.1 * FILTER_REACH),
                in_clip: false,
            }
            .part(rect),
        };
        let layer = Target { size, ..onto };
        self.spend(LAYER * layer.area())?;
        self.children(group, at, layer)?;
        for filter in group.filters() {
            self.filter(filter, at, layer)?;
        }
        if let Some(clip) = group.clip_path() {
            self.clip(clip, at, layer)?;
        }
        if let Some(mask) = group.mask() {
            self.mask(mask, at, layer)?;
        }
        Some(())
    }

    fn clip(&mut self, clip: &ClipPath, at: Transform, onto: Target) -> Spent {
        self.spend(LAYER * onto.area())?;
        let onto = Target {
            in_clip: true,
            ..onto
        };
        self.children(clip.root(), at.pre_concat(clip.transform()), onto)?;
        match clip.clip_path() {
            Some(clip) => self.clip(clip, at, onto),
            None => Some(()),
        }
    }

    fn mask(&mut self, mask: &Mask, at: Transform, onto: Target) -> Spent {
        self.spend(2.0 * LAYER * onto.area())?;
        self.children(mask.root(), at, onto)?;
        match mask.mask() {
            Some(mask) => self.mask(mask, at, onto),
            None => Some(()),
        }
    }

    fn filter(&mut self, filter: &Filter, at: Transform, onto: Target) -> Spent {
        for node in filter.nodes() {
            let each = match &node.primitive {
                Primitive::ConvolveMatrix(m) => FILTER + m.kernel.len() as f32,
                Primitive::Turbulence(_) => NOISE,
                _ => FILTER * (1 + node.inputs.len()) as f32,
            };
            self.spend(each * onto.area())?;
            if let Primitive::Image(root) = &node.primitive {
                let (x, y) = at.get_scale();
                self.children(root, Transform::from_scale(x, y), onto)?;
            }
        }
        Some(())
    }

    fn path(&mut self, path: &Path, at: Transform, onto: Target) -> Spent {
        if !path.is_visible() {
            return Some(());
        }
        let segments = path.data().verbs().len() as f32;
        if let Some(fill) = path.fill() {
            self.paint(fill.paint(), path.bounding_box(), segments, at, onto)?;
        }
        if let Some(stroke) = path.stroke() {
            let bounds = path.data().bounds();
            let dashes = stroke.dasharray().map_or(0.0, |dashes| {
                // At most: a curve is no longer than the lines to its points.
                let length = 3.0 * segments * (bounds.width() + bounds.height());
                let count = length * dashes.len() as f32 / dashes.iter().sum::<f32>();
                count.clamp(0.0, MAX_DASHES)
            });
            let edges = STROKE * (segments + dashes);
            self.paint(stroke.paint(), path.stroke_bounding_box(), edges, at, onto)?;
        }
        Some(())
    }

    fn paint(
        &mut self,
        paint: &Paint,
        bounds: Option<Rect>,
        edges: f32,
        at: Transform,
        onto: Target,
    ) -> Spent {
        let Some(rect) = covered(bounds, at) else {
            return Some(());
        };
        let (width, height) = onto.part(rect);
        self.spend(edges * (NODE + EDGE * height))?;
        let each = match paint {
            Paint::Color(_) => 1.0,
            Paint::LinearGradient(g) => stops(g),
            Paint::RadialGradient(g) => stops(g),
            Paint::Pattern(pattern) => {
                self.pattern(pattern, at)?;
                FILTER
            }
        };
        self.spend(each * width * height)
    }

    fn pattern(&mut self, pattern: &Pattern, at: Transform) -> Spent {
        let (x, y) = at.pre_concat(pattern.transform()).get_scale();
        let rect = pattern.rect();
        let size = ((rect.width() * x).ceil(), (rect.height() * y).ceil());
        let onto = Target {
            size,
            in_clip: false,
        };
        self.spend(LAYER * onto.area())?;
        self.children(pattern.root(), Transform::from_scale(x, y), onto)
    }
}

fn stops(gradient: &BaseGradient) -> f32 {
    use resvg::usvg::ColorInterpolation::LinearRGB;
    let each = match gradient.color_interpolation() {
        LinearRGB => LINEAR_STOPS,
        _ => 1.0,
    };
    1.0 + each * gradient.stops().len() as f32
}

/// Where a rectangle comes to be; none if it's nowhere, as the renderer has it.
fn covered(rect: Option<Rect>, at: Transform) -> Option<Rect> {
    let rect = rect?;
    // A line has no area, but its stroke may.
    let side = |s: f32| s.max(f32::EPSILON);
    NonZeroRect::from_xywh(rect.x(), rect.y(), side(rect.width()), side(rect.height()))
        .map_or(Some(rect), |r| r.transform(at).map(|r| r.to_rect()))
}
