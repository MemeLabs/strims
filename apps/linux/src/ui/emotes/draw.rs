// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Emotes' layers in GTK's scene graph.

use std::collections::BTreeMap;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use strims_emote::{Layer, Matrix, Polygon, Rect, Texture};

/// A copy of its own: the stage counts who holds a texture.
pub fn upload(texture: &Texture) -> gdk::Texture {
    let side = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    gdk::MemoryTexture::new(
        side(texture.width()),
        side(texture.height()),
        gdk::MemoryFormat::R8g8b8a8Premultiplied,
        &glib::Bytes::from(texture.data()),
        texture.width() as usize * 4,
    )
    .upcast()
}

/// Whether both draw the same.
pub fn is_same(a: &[Layer], b: &[Layer]) -> bool {
    let same = |(a, b): (&Layer, &Layer)| {
        a.texture.id() == b.texture.id()
            && a.matrix == b.matrix
            && a.opacity.to_bits() == b.opacity.to_bits()
            && a.clip == b.clip
    };
    a.len() == b.len() && a.iter().zip(b).all(same)
}

/// Draws layers made for `scale` device pixels to a pixel, `shrink` times
/// their size.
pub fn layers(
    layers: &[Layer],
    textures: &BTreeMap<u64, gdk::Texture>,
    scale: f32,
    shrink: f64,
    snapshot: &gtk::Snapshot,
) {
    #[allow(clippy::cast_possible_truncation)]
    let to_px = shrink as f32 / scale;
    snapshot.save();
    snapshot.scale(to_px, to_px);
    for layer in layers {
        let Some(texture) = textures.get(&layer.texture.id()) else {
            continue;
        };
        let Some(transform) = transform(layer.matrix).filter(|_| layer.opacity > 0.0) else {
            continue;
        };
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: layer.texture.width() as f32,
            height: layer.texture.height() as f32,
        };
        let clip = layer
            .clip
            .as_ref()
            .filter(|c| !covers(c, area, layer.matrix));
        if let Some(clip) = clip {
            if clip.points().is_empty() {
                continue;
            }
            match clip.as_rect() {
                Some(r) => snapshot.push_clip(&rect(r)),
                None => snapshot.push_fill(&path(clip), gsk::FillRule::Winding),
            }
        }
        let fades = layer.opacity < 1.0;
        if fades {
            snapshot.push_opacity(layer.opacity.into());
        }
        snapshot.save();
        snapshot.transform(Some(&transform));
        // Whole pixels stay as they are.
        let filter = if layer.matrix.moves() && shrink.to_bits() == 1f64.to_bits() {
            gsk::ScalingFilter::Nearest
        } else {
            gsk::ScalingFilter::Linear
        };
        snapshot.append_scaled_texture(texture, filter, &rect(area));
        snapshot.restore();
        if fades {
            snapshot.pop();
        }
        if clip.is_some() {
            snapshot.pop();
        }
    }
    snapshot.restore();
}

fn rect(r: Rect) -> graphene::Rect {
    graphene::Rect::new(r.x, r.y, r.width, r.height)
}

/// As the moves it's made of, which GTK knows to be flat. None for one that
/// flattens everything.
fn transform(m: Matrix) -> Option<gsk::Transform> {
    let along = m.a.hypot(m.b);
    let up = (m.a * m.d - m.b * m.c) / along;
    if !along.is_finite() || !up.is_finite() || along < 1e-6 || up.abs() < 1e-6 {
        return None;
    }
    let mut out = gsk::Transform::new().translate(&graphene::Point::new(m.e, m.f));
    if m.b != 0.0 || m.a < 0.0 {
        out = out.rotate(m.b.atan2(m.a).to_degrees());
    }
    let lean = (m.a * m.c + m.b * m.d) / along;
    if lean.abs() > 1e-6 {
        out = out.skew((lean / up).atan().to_degrees(), 0.0);
    }
    Some(out.scale(along, up))
}

fn path(polygon: &Polygon) -> gsk::Path {
    let builder = gsk::PathBuilder::new();
    let mut points = polygon.points().iter();
    if let Some((x, y)) = points.next() {
        builder.move_to(*x, *y);
    }
    points.for_each(|(x, y)| builder.line_to(*x, *y));
    builder.close();
    builder.to_path()
}

/// Whether all of `area` is in `clip`, a convex polygon, once `matrix` has
/// placed it.
fn covers(clip: &Polygon, area: Rect, matrix: Matrix) -> bool {
    let corners = [
        (area.x, area.y),
        (area.x + area.width, area.y),
        (area.x + area.width, area.y + area.height),
        (area.x, area.y + area.height),
    ]
    .map(|p| matrix.apply(p));
    let points = clip.points();
    let sides = points.iter().zip(points.iter().cycle().skip(1));
    let (mut left, mut right) = (false, false);
    for (a, b) in sides {
        for p in corners {
            let turn = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
            left |= turn > 0.0;
            right |= turn < 0.0;
        }
    }
    points.len() > 2 && !(left && right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transform_is_its_matrix() {
        for m in [
            [1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
            [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, -2.0, 5.0, 0.0],
            [0.0, 1.5, -1.0, 0.0, 0.0, 0.0],
            [0.8, 0.6, -0.3, 1.2, 7.0, -8.0],
            [0.8, -0.6, 0.9, 0.2, 7.0, -8.0],
        ] {
            let [a, b, c, d, e, f] = m;
            let made = transform(Matrix { a, b, c, d, e, f }).map(|t| t.to_2d());
            let (xx, yx, xy, yy, dx, dy) = made.unwrap_or_default();
            let made = [xx, yx, xy, yy, dx, dy];
            let near = made.iter().zip(m).all(|(x, y)| (x - y).abs() < 1e-3);
            assert!(near, "{m:?}: {made:?}");
        }
        let flat = Matrix {
            a: 0.0,
            ..Matrix::IDENTITY
        };
        assert!(transform(flat).is_none());
    }

    #[test]
    fn a_clip_is_left_out_only_if_it_cuts_nothing() {
        let area = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let clip = Polygon::from(area(0.0, 0.0, 10.0, 10.0));
        let moved = |e, f| Matrix {
            e,
            f,
            ..Matrix::IDENTITY
        };
        let four = area(0.0, 0.0, 4.0, 4.0);
        assert!(covers(&clip, four, moved(0.0, 0.0)));
        assert!(covers(&clip, four, moved(6.0, 6.0)));
        assert!(!covers(&clip, four, moved(7.0, 0.0)));
        assert!(!covers(&clip, four, moved(0.0, -1.0)));
        assert!(!covers(&clip, four, moved(20.0, 20.0)));
        assert!(!covers(
            &clip,
            area(-5.0, -5.0, 20.0, 20.0),
            moved(0.0, 0.0)
        ));
    }
}
