// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Points, rectangles, convex polygons and affine matrices.

use std::ops::{Add, Mul};

use crate::value::{Len, Transform};

pub type Point = (f32, f32);

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub(crate) fn translate(e: f32, f: f32) -> Matrix {
        Matrix {
            e,
            f,
            ..Matrix::IDENTITY
        }
    }

    pub(crate) fn scale(a: f32, d: f32) -> Matrix {
        Matrix {
            a,
            d,
            ..Matrix::IDENTITY
        }
    }

    /// `self` after `first`.
    pub(crate) fn of(self, first: Matrix) -> Matrix {
        let (e, f) = self.apply((first.e, first.f));
        Matrix {
            a: self.a * first.a + self.c * first.b,
            b: self.b * first.a + self.d * first.b,
            c: self.a * first.c + self.c * first.d,
            d: self.b * first.c + self.d * first.d,
            e,
            f,
        }
    }

    pub fn apply(self, (x, y): Point) -> Point {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    /// Whether all it does is move by whole units.
    pub fn moves(self) -> bool {
        let whole = |v: f32| v.fract() == 0.0 && v.abs() < 1e6;
        let still = (self.a, self.b, self.c, self.d) == (1.0, 0.0, 0.0, 1.0);
        still && whole(self.e) && whole(self.f)
    }

    /// None for a matrix that flattens everything.
    pub(crate) fn invert(self) -> Option<Matrix> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Matrix {
            a,
            b,
            c,
            d,
            e: -(a * self.e + c * self.f),
            f: -(b * self.e + d * self.f),
        })
    }

    /// How much this stretches along x and along y.
    pub(crate) fn stretch(self) -> (f32, f32) {
        (self.a.hypot(self.b), self.c.hypot(self.d))
    }

    pub(crate) fn upright(self) -> bool {
        self.b == 0.0 && self.c == 0.0 && self.a > 0.0 && self.d > 0.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub(crate) fn sized(width: f32, height: f32) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        }
    }

    pub(crate) fn grow(self, by: f32) -> Rect {
        Rect {
            x: self.x - by,
            y: self.y - by,
            width: self.width + 2.0 * by,
            height: self.height + 2.0 * by,
        }
    }

    pub(crate) fn right(self) -> f32 {
        self.x + self.width
    }

    pub(crate) fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub(crate) fn is_empty(self) -> bool {
        // Also true of NaN.
        !(self.width > 0.0 && self.height > 0.0)
    }

    pub(crate) fn between(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub(crate) fn meet(self, o: Rect) -> Rect {
        Rect::between(
            self.x.max(o.x),
            self.y.max(o.y),
            self.right().min(o.right()),
            self.bottom().min(o.bottom()),
        )
    }

    pub(crate) fn join(self, o: Rect) -> Rect {
        match (self.is_empty(), o.is_empty()) {
            (true, _) => o,
            (_, true) => self,
            _ => Rect::between(
                self.x.min(o.x),
                self.y.min(o.y),
                self.right().max(o.right()),
                self.bottom().max(o.bottom()),
            ),
        }
    }
}

/// A convex polygon.
#[derive(Clone, Debug, PartialEq)]
pub struct Polygon(pub(crate) Vec<Point>);

impl From<Rect> for Polygon {
    fn from(r: Rect) -> Polygon {
        Polygon(vec![
            (r.x, r.y),
            (r.right(), r.y),
            (r.right(), r.bottom()),
            (r.x, r.bottom()),
        ])
    }
}

/// The radii of `r`'s corners, which all shrink alike if some don't fit beside
/// each other.
pub(crate) fn fitted(r: Rect, corners: [Point; 4]) -> [Point; 4] {
    let [tl, tr, br, bl] = corners;
    let k = [
        (r.width, tl.0 + tr.0),
        (r.width, bl.0 + br.0),
        (r.height, tl.1 + bl.1),
        (r.height, tr.1 + br.1),
    ]
    .into_iter()
    .filter(|(side, sum)| sum > side)
    .fold(1.0f32, |k, (side, sum)| k.min(side / sum));
    corners.map(|(x, y)| (x * k, y * k))
}

impl Polygon {
    /// The corners, in order around it.
    pub fn points(&self) -> &[Point] {
        &self.0
    }

    /// `r` with its corners rounded off by quarters of ellipses, each given
    /// from the top left one clockwise by its two radii.
    pub(crate) fn rounded(r: Rect, corners: [Point; 4]) -> Polygon {
        /// Sides to a quarter turn.
        const SIDES: usize = 12;
        let [tl, tr, br, bl] = fitted(r, corners);
        let at = [
            (tl, r.x, r.y, (-1.0, 0.0), (0.0, -1.0)),
            (tr, r.right(), r.y, (0.0, -1.0), (1.0, 0.0)),
            (br, r.right(), r.bottom(), (1.0, 0.0), (0.0, 1.0)),
            (bl, r.x, r.bottom(), (0.0, 1.0), (-1.0, 0.0)),
        ];
        let mut out: Vec<Point> = Vec::new();
        for ((rx, ry), x, y, from, to) in at {
            if !(rx > 0.0 && ry > 0.0) {
                out.push((x, y));
                continue;
            }
            // The ellipse's middle is in from the corner on both sides.
            let (cx, cy) = (x - (from.0 + to.0) * rx, y - (from.1 + to.1) * ry);
            // Quarters that meet share a point.
            let first = match out.last() {
                Some(&(px, py)) => {
                    let (sx, sy): Point = (cx + from.0 * rx, cy + from.1 * ry);
                    usize::from((sx - px).hypot(sy - py) < 1e-2)
                }
                None => 0,
            };
            for i in first..=SIDES {
                let turn = std::f32::consts::FRAC_PI_2 * i as f32 / SIDES as f32;
                let (s, c) = turn.sin_cos();
                out.push((
                    cx + (from.0 * c + to.0 * s) * rx,
                    cy + (from.1 * c + to.1 * s) * ry,
                ));
            }
        }
        Polygon(out)
    }

    /// The rectangle this is, if its sides are upright.
    pub fn as_rect(&self) -> Option<Rect> {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let [a, b, c, d] = *self.0.as_slice() else {
            return None;
        };
        let one = near(a.1, b.1) && near(b.0, c.0) && near(c.1, d.1) && near(d.0, a.0);
        let other = near(a.0, b.0) && near(b.1, c.1) && near(c.0, d.0) && near(d.1, a.1);
        (one || other).then(|| self.bounds())
    }

    pub fn bounds(&self) -> Rect {
        let fold = |pick: fn(&Point) -> f32| {
            self.0
                .iter()
                .map(pick)
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        };
        if self.0.is_empty() {
            return Rect::default();
        }
        let ((left, right), (top, bottom)) = (fold(|p| p.0), fold(|p| p.1));
        Rect::between(left, top, right, bottom)
    }

    pub(crate) fn map(&self, m: Matrix) -> Polygon {
        Polygon(self.0.iter().map(|p| m.apply(*p)).collect())
    }

    /// Its sides, without any too short to say which way they run.
    fn edges(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        const SHORT: f32 = 1e-2;
        self.0
            .iter()
            .copied()
            .zip(self.0.iter().copied().cycle().skip(1))
            .filter(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1) > SHORT)
    }

    fn area(&self) -> f32 {
        self.edges()
            .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
            .sum::<f32>()
            / 2.0
    }

    /// How far inside the edge from `a` to `b` is `p`, given the way round.
    fn inside(a: Point, b: Point, p: Point, sign: f32) -> f32 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        sign * (dx * (p.1 - a.1) - dy * (p.0 - a.0)) / dx.hypot(dy).max(1e-9)
    }

    pub(crate) fn contains(&self, other: &Polygon) -> bool {
        let sign = self.area().signum();
        self.edges().count() >= 3
            && self.edges().all(|(a, b)| {
                other
                    .0
                    .iter()
                    .all(|p| Polygon::inside(a, b, *p, sign) > -1e-2)
            })
    }

    /// What's in both. Empty if nothing is.
    pub(crate) fn meet(&self, other: &Polygon) -> Polygon {
        let area = other.area();
        if !area.is_finite() || area.abs() < 1e-6 || other.edges().count() < 3 {
            return Polygon(Vec::new());
        }
        let sign = area.signum();
        let mut out = self.0.clone();
        for (a, b) in other.edges() {
            let mut kept = Vec::with_capacity(out.len() + 1);
            for (p, q) in out.iter().copied().zip(out.iter().copied().cycle().skip(1)) {
                let (dp, dq) = (
                    Polygon::inside(a, b, p, sign),
                    Polygon::inside(a, b, q, sign),
                );
                if dp >= 0.0 {
                    kept.push(p);
                }
                if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
                    let t = dp / (dp - dq);
                    kept.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
                }
            }
            out = kept;
        }
        match out.len() {
            0..=2 => Polygon(Vec::new()),
            _ => Polygon(out),
        }
    }
}

#[derive(Clone, Copy)]
struct Vec3(f32, f32, f32);

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, k: f32) -> Vec3 {
        Vec3(self.0 * k, self.1 * k, self.2 * k)
    }
}

/// A 3D affine transform by its columns.
#[derive(Clone, Copy)]
struct Solid(Vec3, Vec3, Vec3, Vec3);

impl Solid {
    fn turn(self, v: Vec3) -> Vec3 {
        self.0 * v.0 + self.1 * v.1 + self.2 * v.2
    }

    fn of(self, first: Solid) -> Solid {
        Solid(
            self.turn(first.0),
            self.turn(first.1),
            self.turn(first.2),
            self.turn(first.3) + self.3,
        )
    }
}

/// `list` flattened onto the page, for a box of `width` by `height`. With no
/// perspective, depth only ever drops out.
pub(crate) fn flatten(list: &[Transform], width: f32, height: f32) -> Matrix {
    let (x, y, z, o) = (
        Vec3(1.0, 0.0, 0.0),
        Vec3(0.0, 1.0, 0.0),
        Vec3(0.0, 0.0, 1.0),
        Vec3(0.0, 0.0, 0.0),
    );
    let turn = |degrees: f32| {
        // Quarter turns come out exact.
        let (sin, cos) = degrees.rem_euclid(360.0).to_radians().sin_cos();
        let tidy = |v: f32| if v.abs() < 1e-6 { 0.0 } else { v };
        (tidy(sin), tidy(cos))
    };
    let all = list.iter().fold(Solid(x, y, z, o), |all, t| {
        all.of(match t.clone() {
            Transform::Translate(tx, ty, tz) => {
                Solid(x, y, z, Vec3(tx.of(width), ty.of(height), tz))
            }
            Transform::Scale(sx, sy, sz) => Solid(x * sx, y * sy, z * sz, o),
            Transform::RotateX(d) => {
                let (s, c) = turn(d);
                Solid(x, Vec3(0.0, c, s), Vec3(0.0, -s, c), o)
            }
            Transform::RotateY(d) => {
                let (s, c) = turn(d);
                Solid(Vec3(c, 0.0, -s), y, Vec3(s, 0.0, c), o)
            }
            Transform::RotateZ(d) => {
                let (s, c) = turn(d);
                Solid(Vec3(c, s, 0.0), Vec3(-s, c, 0.0), z, o)
            }
            Transform::Skew(ax, ay) => Solid(
                Vec3(1.0, ay.to_radians().tan(), 0.0),
                Vec3(ax.to_radians().tan(), 1.0, 0.0),
                z,
                o,
            ),
            Transform::Matrix([a, b, c, d, e, f]) => {
                Solid(Vec3(a, b, 0.0), Vec3(c, d, 0.0), z, Vec3(e, f, 0.0))
            }
            Transform::Mix(ends, t) => {
                let [from, to] = &*ends;
                let (from, to) = (flatten(from, width, height), flatten(to, width, height));
                let Matrix { a, b, c, d, e, f } =
                    mixed(from, to, t).unwrap_or(if t < 0.5 { from } else { to });
                Solid(Vec3(a, b, 0.0), Vec3(c, d, 0.0), z, Vec3(e, f, 0.0))
            }
        })
    });
    Matrix {
        a: all.0.0,
        b: all.0.1,
        c: all.1.0,
        d: all.1.1,
        e: all.3.0,
        f: all.3.1,
    }
}

/// A matrix taken apart: a move after a turn after a shear after a stretch.
struct Parts {
    shift: Point,
    degrees: f32,
    shear: f32,
    scale: Point,
}

fn parts(m: Matrix) -> Option<Parts> {
    m.invert()?;
    let area = m.a * m.d - m.b * m.c;
    let across = m.a.hypot(m.b);
    // One flipped is flipped along the axis that has turned more.
    let sx = if area < 0.0 && m.a < m.d {
        -across
    } else {
        across
    };
    if sx.abs() < 1e-6 {
        return None;
    }
    let (x, sy) = ((m.a / sx, m.b / sx), area / sx);
    Some(Parts {
        shift: (m.e, m.f),
        degrees: x.1.atan2(x.0).to_degrees(),
        shear: (x.0 * m.c + x.1 * m.d) / sy,
        scale: (sx, sy),
    })
}

/// Part way between two matrices, none if either can't be taken apart.
fn mixed(from: Matrix, to: Matrix, t: f32) -> Option<Matrix> {
    let (mut a, mut b) = (parts(from)?, parts(to)?);
    // Two flips across are half a turn.
    if (a.scale.0 < 0.0 && b.scale.1 < 0.0) || (a.scale.1 < 0.0 && b.scale.0 < 0.0) {
        a.scale = (-a.scale.0, -a.scale.1);
        a.degrees += if a.degrees < 0.0 { 180.0 } else { -180.0 };
    }
    // The short way round.
    if (a.degrees - b.degrees).abs() > 180.0 {
        match a.degrees > b.degrees {
            true => a.degrees -= 360.0,
            false => b.degrees -= 360.0,
        }
    }
    let one = |a: f32, b: f32| a + (b - a) * t;
    let two = |a: Point, b: Point| (one(a.0, b.0), one(a.1, b.1));
    let (shift, scale) = (two(a.shift, b.shift), two(a.scale, b.scale));
    let shear = one(a.shear, b.shear);
    let (sin, cos) = one(a.degrees, b.degrees).to_radians().sin_cos();
    Some(Matrix {
        a: cos * scale.0,
        b: sin * scale.0,
        c: (cos * shear - sin) * scale.1,
        d: (sin * shear + cos) * scale.1,
        e: shift.0,
        f: shift.1,
    })
}

pub(crate) fn about(m: Matrix, origin: [Len; 2], width: f32, height: f32) -> Matrix {
    let [x, y] = origin;
    let (x, y) = (x.of(width), y.of(height));
    Matrix::translate(x, y).of(m).of(Matrix::translate(-x, -y))
}
