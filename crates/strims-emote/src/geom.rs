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

impl Polygon {
    /// The corners, in order around it.
    pub fn points(&self) -> &[Point] {
        &self.0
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

    fn edges(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        self.0
            .iter()
            .copied()
            .zip(self.0.iter().copied().cycle().skip(1))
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
        self.edges().all(|(a, b)| {
            other
                .0
                .iter()
                .all(|p| Polygon::inside(a, b, *p, sign) > -1e-2)
        })
    }

    /// What's in both. Empty if nothing is.
    pub(crate) fn meet(&self, other: &Polygon) -> Polygon {
        let area = other.area();
        if !area.is_finite() || area.abs() < 1e-6 {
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
        all.of(match *t {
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

pub(crate) fn about(m: Matrix, origin: [Len; 2], width: f32, height: f32) -> Matrix {
    let [x, y] = origin;
    let (x, y) = (x.of(width), y.of(height));
    Matrix::translate(x, y).of(m).of(Matrix::translate(-x, -y))
}
