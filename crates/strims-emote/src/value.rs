// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Property values: read from tokens, and interpolated between keyframes.

use std::collections::BTreeMap;
use std::sync::Arc;

use tiny_skia::BlendMode;

use crate::css::{Tok, split};
use crate::image::ImageSet;
use crate::style::{Prop, Value};

/// The longest length a sheet can name, in px.
const MAX_LENGTH: f64 = 16384.0;
/// The widest blur, in px of standard deviation.
const MAX_BLUR: f32 = 32.0;
/// The most entries in a list: layers, filters, transforms, animations.
const MAX_LIST: usize = 16;
/// The most tokens a value's variables can expand to.
const MAX_EXPANDED: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub struct Unsupported;

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Set(Value),
    Inherit(Prop),
    Custom(Arc<str>, Arc<[Tok]>),
    /// A property whose value has variables in it.
    Deferred(Arc<str>, Arc<[Tok]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decl {
    pub important: bool,
    pub body: Body,
}

/// Properties that change nothing an emote shows.
const INERT: [&str; 6] = [
    "pointer-events",
    "transform-style",
    "will-change",
    "cursor",
    "user-select",
    "backface-visibility",
];

pub fn declaration(name: &str, toks: &[Tok], important: bool) -> Result<Vec<Decl>, Unsupported> {
    let bodies = if name.starts_with("--") {
        vec![Body::Custom(name.into(), toks.into())]
    } else if INERT.contains(&name) {
        Vec::new()
    } else if has_var(toks) {
        if !Prop::known(name) {
            return Err(Unsupported);
        }
        vec![Body::Deferred(name.into(), toks.into())]
    } else {
        bodies_of(name, toks).ok_or(Unsupported)?
    };
    Ok(bodies
        .into_iter()
        .map(|body| Decl { important, body })
        .collect())
}

/// What a declaration without variables does.
pub fn bodies_of(name: &str, toks: &[Tok]) -> Option<Vec<Body>> {
    if whole(toks, |c| c.word(&["inherit"])).is_some() {
        return Prop::named(name).map(|p| vec![Body::Inherit(p)]);
    }
    Some(property(name, toks)?.into_iter().map(Body::Set).collect())
}

fn has_var(toks: &[Tok]) -> bool {
    toks.iter().any(|t| match t {
        Tok::Func(name, args) => &**name == "var" || has_var(args),
        Tok::Paren(inner) => has_var(inner),
        _ => false,
    })
}

pub type Vars = BTreeMap<Arc<str>, Arc<[Tok]>>;

/// `toks` with its variables replaced, or none if one is missing or they
/// expand to too much.
pub fn substitute(toks: &[Tok], vars: &Vars) -> Option<Vec<Tok>> {
    expand(toks, vars, 0, &mut { MAX_EXPANDED })
}

fn expand(toks: &[Tok], vars: &Vars, depth: usize, left: &mut usize) -> Option<Vec<Tok>> {
    if depth > 32 {
        return None;
    }
    let mut out = Vec::new();
    for t in toks {
        *left = left.checked_sub(1)?;
        match t {
            Tok::Func(name, args) if &**name == "var" => {
                let mut parts = args.splitn(2, |t| *t == Tok::Comma);
                let name = parts.next()?.iter().find_map(Tok::ident)?;
                match (vars.get(name), parts.next()) {
                    (Some(value), _) => out.extend(expand(value, vars, depth + 1, left)?),
                    (None, Some(fallback)) => out.extend(expand(fallback, vars, depth + 1, left)?),
                    (None, None) => return None,
                }
            }
            Tok::Func(name, args) => out.push(Tok::Func(
                name.clone(),
                expand(args, vars, depth + 1, left)?,
            )),
            Tok::Paren(inner) => out.push(Tok::Paren(expand(inner, vars, depth + 1, left)?)),
            t => out.push(t.clone()),
        }
    }
    Some(out)
}

/// A length: px plus a percentage of something known at layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Len {
    pub px: f32,
    /// 100% is 1.
    pub pct: f32,
}

impl Len {
    pub const ZERO: Len = Len { px: 0.0, pct: 0.0 };
    pub const HALF: Len = Len { px: 0.0, pct: 0.5 };
    pub const FULL: Len = Len { px: 0.0, pct: 1.0 };

    pub fn of(self, base: f32) -> f32 {
        self.px + self.pct * base
    }
}

/// Straight sRGB, each from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gradient {
    /// The angle, clockwise from up.
    Linear { degrees: f32, stops: Vec<Stop> },
    /// An ellipse through the farthest corner, about `center`.
    Radial { center: [Len; 2], stops: Vec<Stop> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub color: Rgba,
    /// Along the gradient's line.
    pub at: Option<Len>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
    None,
    Images(ImageSet),
    Gradient(Gradient),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Cover,
    Contain,
    /// Width and height; none for auto.
    Given([Option<Len>; 2]),
}

impl Size {
    pub const AUTO: Size = Size::Given([None; 2]);
}

/// A clip's corners, none for no clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline(pub Vec<[Len; 2]>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    /// Times the font size.
    Times(f32),
    Px(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visible(pub bool);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Blur(f32),
    Shadow {
        x: f32,
        y: f32,
        blur: f32,
        color: Rgba,
    },
    Grayscale(f32),
    Sepia(f32),
    Saturate(f32),
    HueRotate(f32),
    Invert(f32),
    Brightness(f32),
    Contrast(f32),
    Opacity(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transform {
    Translate(Len, Len, f32),
    Scale(f32, f32, f32),
    RotateX(f32),
    RotateY(f32),
    RotateZ(f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Timing {
    Bezier(f32, f32, f32, f32),
    Steps { count: f32, start: bool },
}

impl Timing {
    pub const LINEAR: Timing = Timing::Bezier(0.0, 0.0, 1.0, 1.0);
    pub const EASE: Timing = Timing::Bezier(0.25, 0.1, 0.25, 1.0);

    pub fn at(self, x: f32) -> f32 {
        match self {
            Timing::Steps { count, start } => {
                ((x * count).floor() + if start { 1.0 } else { 0.0 }).clamp(0.0, count) / count
            }
            Timing::LINEAR => x,
            Timing::Bezier(x1, y1, x2, y2) => {
                let curve = |a: f32, b: f32, s: f32| {
                    let r = 1.0 - s;
                    3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
                };
                let (mut low, mut high) = (0.0f32, 1.0f32);
                for _ in 0..22 {
                    let mid = (low + high) / 2.0;
                    match curve(x1, x2, mid) < x {
                        true => low = mid,
                        false => high = mid,
                    }
                }
                curve(y1, y2, (low + high) / 2.0)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Direction {
    pub reverse: bool,
    pub alternate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub before: bool,
    pub after: bool,
}

/// Interpolation. None where the values don't mix, which then swap halfway.
pub trait Lerp: Sized {
    fn lerp(&self, _to: &Self, _t: f32) -> Option<Self> {
        None
    }

    /// The value of this kind that does nothing, which stands in for one a
    /// shorter list lacks.
    fn idle(&self) -> Option<Self> {
        None
    }
}

macro_rules! discrete {
    ($($t:ty),* $(,)?) => { $(impl Lerp for $t {})* };
}
discrete!(
    bool,
    String,
    Direction,
    Fill,
    Timing,
    LineHeight,
    Picture,
    BlendMode,
    Option<i32>,
    Option<String>,
    (bool, bool)
);

impl Lerp for f32 {
    fn lerp(&self, to: &f32, t: f32) -> Option<f32> {
        Some(self + (to - self) * t)
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Lerp for Len {
    fn lerp(&self, to: &Len, t: f32) -> Option<Len> {
        Some(Len {
            px: mix(self.px, to.px, t),
            pct: mix(self.pct, to.pct, t),
        })
    }
}

impl Lerp for Option<Len> {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (Some(a), Some(b)) => Some(Some(a.lerp(b, t)?)),
            (None, None) => Some(None),
            _ => None,
        }
    }
}

impl Lerp for Rgba {
    fn lerp(&self, to: &Rgba, t: f32) -> Option<Rgba> {
        let a = mix(self.a, to.a, t).clamp(0.0, 1.0);
        let c = |x: f32, y: f32| {
            if a > 0.0 {
                (mix(x * self.a, y * to.a, t) / a).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Some(Rgba {
            r: c(self.r, to.r),
            g: c(self.g, to.g),
            b: c(self.b, to.b),
            a,
        })
    }
}

impl Lerp for Visible {
    fn lerp(&self, to: &Visible, t: f32) -> Option<Visible> {
        Some(match t {
            t if t <= 0.0 => *self,
            t if t >= 1.0 => *to,
            _ => Visible(self.0 || to.0),
        })
    }
}

impl Lerp for Size {
    fn lerp(&self, to: &Size, t: f32) -> Option<Size> {
        match (self, to) {
            (Size::Given([aw, ah]), Size::Given([bw, bh])) => {
                Some(Size::Given([aw.lerp(bw, t)?, ah.lerp(bh, t)?]))
            }
            (a, b) if a == b => Some(*a),
            _ => None,
        }
    }
}

impl<T: Lerp> Lerp for [T; 2] {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        let ([ax, ay], [bx, by]) = (self, to);
        Some([ax.lerp(bx, t)?, ay.lerp(by, t)?])
    }
}

impl Lerp for Outline {
    fn lerp(&self, to: &Outline, t: f32) -> Option<Outline> {
        (self.0.len() == to.0.len())
            .then(|| self.0.lerp(&to.0, t).map(Outline))
            .flatten()
    }
}

/// The shorter list is made up with idle entries, or where there are none, as
/// for backgrounds' positions, both repeat until they end together.
impl<T: Lerp + Clone> Lerp for Vec<T> {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        let (a, b) = (self.len(), to.len());
        if a != b && a > 0 && b > 0 && self.iter().chain(to).all(|v| v.idle().is_none()) {
            let common = (a..=a * b).step_by(a).find(|n| n % b == 0)?;
            let pairs = self.iter().cycle().zip(to.iter().cycle());
            return pairs.take(common).map(|(a, b)| a.lerp(b, t)).collect();
        }
        (0..self.len().max(to.len()))
            .map(|i| match (self.get(i), to.get(i)) {
                (Some(a), Some(b)) => a.lerp(b, t),
                (Some(a), None) => a.lerp(&a.idle()?, t),
                (None, Some(b)) => b.idle()?.lerp(b, t),
                (None, None) => None,
            })
            .collect()
    }
}

impl Filter {
    /// The nearest filter there is.
    pub fn bounded(self) -> Filter {
        use Filter::*;
        match self {
            Blur(v) => Blur(v.clamp(0.0, MAX_BLUR)),
            Shadow { x, y, blur, color } => Shadow {
                x,
                y,
                blur: blur.clamp(0.0, MAX_BLUR),
                color,
            },
            Grayscale(v) => Grayscale(v.clamp(0.0, 1.0)),
            Sepia(v) => Sepia(v.clamp(0.0, 1.0)),
            Saturate(v) => Saturate(v.max(0.0)),
            HueRotate(v) => HueRotate(v),
            Invert(v) => Invert(v.clamp(0.0, 1.0)),
            Brightness(v) => Brightness(v.max(0.0)),
            Contrast(v) => Contrast(v.max(0.0)),
            Opacity(v) => Opacity(v.clamp(0.0, 1.0)),
        }
    }
}

impl Lerp for Filter {
    fn lerp(&self, to: &Filter, t: f32) -> Option<Filter> {
        use Filter::*;
        Some(match (*self, *to) {
            (Blur(a), Blur(b)) => Blur(mix(a, b, t)),
            (
                Shadow { x, y, blur, color },
                Shadow {
                    x: x2,
                    y: y2,
                    blur: blur2,
                    color: color2,
                },
            ) => Shadow {
                x: mix(x, x2, t),
                y: mix(y, y2, t),
                blur: mix(blur, blur2, t),
                color: color.lerp(&color2, t)?,
            },
            (Grayscale(a), Grayscale(b)) => Grayscale(mix(a, b, t)),
            (Sepia(a), Sepia(b)) => Sepia(mix(a, b, t)),
            (Saturate(a), Saturate(b)) => Saturate(mix(a, b, t)),
            (HueRotate(a), HueRotate(b)) => HueRotate(mix(a, b, t)),
            (Invert(a), Invert(b)) => Invert(mix(a, b, t)),
            (Brightness(a), Brightness(b)) => Brightness(mix(a, b, t)),
            (Contrast(a), Contrast(b)) => Contrast(mix(a, b, t)),
            (Opacity(a), Opacity(b)) => Opacity(mix(a, b, t)),
            _ => return None,
        })
    }

    fn idle(&self) -> Option<Filter> {
        use Filter::*;
        Some(match self {
            Blur(_) => Blur(0.0),
            Shadow { .. } => Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                color: Rgba::default(),
            },
            Grayscale(_) => Grayscale(0.0),
            Sepia(_) => Sepia(0.0),
            Saturate(_) => Saturate(1.0),
            HueRotate(_) => HueRotate(0.0),
            Invert(_) => Invert(0.0),
            Brightness(_) => Brightness(1.0),
            Contrast(_) => Contrast(1.0),
            Opacity(_) => Opacity(1.0),
        })
    }
}

impl Lerp for Transform {
    fn lerp(&self, to: &Transform, t: f32) -> Option<Transform> {
        use Transform::*;
        Some(match (*self, *to) {
            (Translate(x, y, z), Translate(x2, y2, z2)) => {
                Translate(x.lerp(&x2, t)?, y.lerp(&y2, t)?, mix(z, z2, t))
            }
            (Scale(x, y, z), Scale(x2, y2, z2)) => {
                Scale(mix(x, x2, t), mix(y, y2, t), mix(z, z2, t))
            }
            (RotateX(a), RotateX(b)) => RotateX(mix(a, b, t)),
            (RotateY(a), RotateY(b)) => RotateY(mix(a, b, t)),
            (RotateZ(a), RotateZ(b)) => RotateZ(mix(a, b, t)),
            (Skew(x, y), Skew(x2, y2)) => Skew(mix(x, x2, t), mix(y, y2, t)),
            _ => return None,
        })
    }

    fn idle(&self) -> Option<Transform> {
        use Transform::*;
        Some(match self {
            Translate(..) => Translate(Len::ZERO, Len::ZERO, 0.0),
            Scale(..) => Scale(1.0, 1.0, 1.0),
            RotateX(_) => RotateX(0.0),
            RotateY(_) => RotateY(0.0),
            RotateZ(_) => RotateZ(0.0),
            Skew(..) => Skew(0.0, 0.0),
            Matrix(_) => Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        })
    }
}

/// Tokens being read, whitespace skipped.
#[derive(Clone, Copy)]
struct Cur<'a>(&'a [Tok]);

impl<'a> Cur<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.0.iter().find(|t| **t != Tok::Ws)
    }

    fn next(&mut self) -> Option<&'a Tok> {
        let at = self.0.iter().position(|t| *t != Tok::Ws)?;
        let tok = self.0.get(at);
        self.0 = self.0.get(at + 1..).unwrap_or_default();
        tok
    }

    fn done(&self) -> bool {
        self.peek().is_none()
    }

    /// What `read` makes of the next tokens, which are left if it's nothing.
    fn take<T>(&mut self, read: impl FnOnce(&mut Cur<'a>) -> Option<T>) -> Option<T> {
        let mut ahead = *self;
        let out = read(&mut ahead)?;
        *self = ahead;
        Some(out)
    }

    fn word(&mut self, words: &[&str]) -> Option<&'a str> {
        self.take(|c| c.next()?.ident().filter(|i| words.contains(i)))
    }

    fn len(&mut self) -> Option<Len> {
        self.take(|c| amount(c.next()?)?.len())
    }

    fn number(&mut self) -> Option<f32> {
        self.take(|c| amount(c.next()?)?.number())
    }

    /// A number, or a percentage of 1.
    fn ratio(&mut self) -> Option<f32> {
        self.take(|c| amount(c.next()?)?.ratio())
    }

    fn angle(&mut self) -> Option<f32> {
        self.take(|c| amount(c.next()?)?.angle())
    }

    fn time(&mut self) -> Option<f32> {
        self.take(|c| amount(c.next()?)?.time())
    }
}

/// All of `toks` as one `read`.
fn whole<'a, T>(toks: &'a [Tok], read: impl FnOnce(&mut Cur<'a>) -> Option<T>) -> Option<T> {
    let mut c = Cur(toks);
    let out = read(&mut c)?;
    c.done().then_some(out)
}

/// Each comma-separated part of `toks` as one `read`.
fn list<'a, T>(toks: &'a [Tok], mut read: impl FnMut(&mut Cur<'a>) -> Option<T>) -> Option<Vec<T>> {
    let out: Vec<T> = split(toks, &Tok::Comma)
        .take(MAX_LIST + 1)
        .map(|t| whole(t, &mut read))
        .collect::<Option<_>>()?;
    (out.len() <= MAX_LIST).then_some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Number,
    Length,
    Ms,
    Degrees,
}

/// A number with its unit, and a percentage beside it.
#[derive(Clone, Copy)]
struct Amount {
    unit: Unit,
    v: f64,
    pct: f64,
}

impl Amount {
    fn len(self) -> Option<Len> {
        let ok = match self.unit {
            Unit::Length => true,
            Unit::Number => self.v == 0.0,
            _ => false,
        };
        let fits = self.v.abs() <= MAX_LENGTH && self.pct.abs() <= 100.0 * MAX_LENGTH;
        (ok && fits).then_some(Len {
            px: self.v as f32,
            pct: (self.pct / 100.0) as f32,
        })
    }

    fn number(self) -> Option<f32> {
        (self.unit == Unit::Number && self.v.abs() <= 1e9).then_some(self.v as f32)
    }

    fn ratio(self) -> Option<f32> {
        match self.unit {
            Unit::Length if self.v == 0.0 && self.pct.abs() <= 1e9 => {
                Some((self.pct / 100.0) as f32)
            }
            _ => self.number(),
        }
    }

    fn angle(self) -> Option<f32> {
        let ok = self.unit == Unit::Degrees || (self.unit == Unit::Number && self.v == 0.0);
        (ok && self.v.abs() <= 1e6).then_some(self.v as f32)
    }

    fn time(self) -> Option<f32> {
        (self.unit == Unit::Ms && self.v.abs() <= 1e9).then_some(self.v as f32)
    }
}

fn amount(t: &Tok) -> Option<Amount> {
    let of = |unit, v: f64| Amount { unit, v, pct: 0.0 };
    match t {
        Tok::Num(v) => Some(of(Unit::Number, (*v).into())),
        Tok::Pct(v) => Some(Amount {
            unit: Unit::Length,
            v: 0.0,
            pct: (*v).into(),
        }),
        Tok::Dim(v, unit) => {
            let v = f64::from(*v);
            Some(match &**unit {
                "px" => of(Unit::Length, v),
                "ms" => of(Unit::Ms, v),
                "s" => of(Unit::Ms, v * 1e3),
                "deg" => of(Unit::Degrees, v),
                "turn" => of(Unit::Degrees, v * 360.0),
                "rad" => of(Unit::Degrees, v.to_degrees()),
                "grad" => of(Unit::Degrees, v * 0.9),
                _ => return None,
            })
        }
        Tok::Paren(inner) => whole(inner, sum),
        Tok::Func(name, args) => match &**name {
            "calc" => whole(args, sum),
            "max" | "min" => {
                let all = list(args, sum)?;
                let better = |a: f64, b: f64| if &**name == "max" { a.max(b) } else { a.min(b) };
                all.into_iter().map(Some).reduce(|a, b| {
                    let (a, b) = (a?, b?);
                    let (a_pct, b_pct) = (a.pct != 0.0, b.pct != 0.0);
                    // px against a percentage isn't known before layout.
                    let mixed =
                        (a_pct && b.v != 0.0) || (b_pct && a.v != 0.0) || (a_pct && a.v != 0.0);
                    (a.unit == b.unit && !mixed).then(|| Amount {
                        unit: a.unit,
                        v: better(a.v, b.v),
                        pct: better(a.pct, b.pct),
                    })
                })?
            }
            _ => None,
        },
        _ => None,
    }
}

fn sum(c: &mut Cur<'_>) -> Option<Amount> {
    let mut total = product(c)?;
    while let Some(sign) = c.take(|c| match c.next()? {
        Tok::Delim('+') => Some(1.0),
        Tok::Delim('-') => Some(-1.0),
        _ => None,
    }) {
        let b = product(c)?;
        if b.unit != total.unit {
            return None;
        }
        total.v += sign * b.v;
        total.pct += sign * b.pct;
    }
    (total.v.is_finite() && total.pct.is_finite()).then_some(total)
}

fn product(c: &mut Cur<'_>) -> Option<Amount> {
    let mut total = amount(c.next()?)?;
    while let Some(divide) = c.take(|c| match c.next()? {
        Tok::Delim('*') => Some(false),
        Tok::Delim('/') => Some(true),
        _ => None,
    }) {
        let b = amount(c.next()?)?;
        let (a, by) = match (total.unit, b.unit) {
            (_, Unit::Number) => (total, if divide { 1.0 / b.v } else { b.v }),
            (Unit::Number, _) if !divide => (b, total.v),
            _ => return None,
        };
        total = Amount {
            unit: a.unit,
            v: a.v * by,
            pct: a.pct * by,
        };
    }
    Some(total)
}

fn color(c: &mut Cur<'_>) -> Option<Rgba> {
    let of = |(r, g, b): (u8, u8, u8), a: f32| Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a,
    };
    c.take(|c| match c.next()? {
        Tok::Hash(hex) => cssparser::color::parse_hash_color(hex.as_bytes())
            .ok()
            .map(|(r, g, b, a)| of((r, g, b), a)),
        Tok::Ident(name) if name.eq_ignore_ascii_case("transparent") => Some(Rgba::default()),
        Tok::Ident(name) => cssparser::color::parse_named_color(name)
            .ok()
            .map(|rgb| of(rgb, 1.0)),
        Tok::Func(name, args) if matches!(&**name, "rgb" | "rgba" | "hsl" | "hsla") => {
            let args: Vec<Tok> = args
                .iter()
                .filter(|t| !matches!(t, Tok::Comma | Tok::Delim('/')))
                .cloned()
                .collect();
            let mut c = Cur(&args);
            let unit = |v: f32| v.clamp(0.0, 1.0);
            let (r, g, b) = if name.starts_with("rgb") {
                let mut channel = || {
                    let percent = matches!(c.peek(), Some(Tok::Pct(_)));
                    c.ratio().map(|v| if percent { v } else { v / 255.0 })
                };
                (channel()?, channel()?, channel()?)
            } else {
                let h = c.angle().or_else(|| c.number())?;
                let (s, l) = (unit(c.ratio()?), unit(c.ratio()?));
                let f = |n: f32| {
                    let k = (n + h / 30.0).rem_euclid(12.0);
                    l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
                };
                (f(0.0), f(8.0), f(4.0))
            };
            let a = if c.done() { 1.0 } else { unit(c.ratio()?) };
            c.done().then(|| Rgba {
                r: unit(r),
                g: unit(g),
                b: unit(b),
                a,
            })
        }
        _ => None,
    })
}

fn position(c: &mut Cur<'_>) -> Option<[Len; 2]> {
    let place = |c: &mut Cur<'_>, near: &str, far: &str| match c.word(&["center", near, far]) {
        Some("center") => Some(Len::HALF),
        Some(w) => Some(if w == near { Len::ZERO } else { Len::FULL }),
        None => c.len(),
    };
    if let Some(y) = c.word(&["top", "bottom"]) {
        let y = if y == "top" { Len::ZERO } else { Len::FULL };
        return Some([place(c, "left", "right").unwrap_or(Len::HALF), y]);
    }
    let x = place(c, "left", "right")?;
    Some([x, place(c, "top", "bottom").unwrap_or(Len::HALF)])
}

fn size(c: &mut Cur<'_>) -> Option<Size> {
    match c.word(&["cover", "contain"]) {
        Some("cover") => return Some(Size::Cover),
        Some(_) => return Some(Size::Contain),
        None => {}
    }
    let side = |c: &mut Cur<'_>| match c.word(&["auto"]) {
        Some(_) => Some(None),
        None => c.len().map(Some),
    };
    let w = side(c)?;
    Some(Size::Given([w, side(c).unwrap_or(None)]))
}

fn repeat(c: &mut Cur<'_>) -> Option<(bool, bool)> {
    let word = |c: &mut Cur<'_>| c.word(&["repeat", "no-repeat"]).map(|w| w == "repeat");
    match c.word(&["repeat-x", "repeat-y"]) {
        Some(w) => Some((w == "repeat-x", w == "repeat-y")),
        None => {
            let x = word(c)?;
            Some((x, word(c).unwrap_or(x)))
        }
    }
}

fn stops(parts: &[&[Tok]]) -> Option<Vec<Stop>> {
    let mut out = Vec::new();
    for part in parts {
        let mut c = Cur(part);
        let color = color(&mut c)?;
        let at = c.len();
        out.push(Stop { color, at });
        if at.is_some()
            && let Some(at) = c.len()
        {
            out.push(Stop {
                color,
                at: Some(at),
            });
        }
        if !c.done() {
            return None;
        }
    }
    (2..=64).contains(&out.len()).then_some(out)
}

fn picture(c: &mut Cur<'_>) -> Option<Picture> {
    c.take(|c| match c.next()? {
        Tok::Ident(none) if &**none == "none" => Some(Picture::None),
        Tok::Image(set) => Some(Picture::Images(set.clone())),
        Tok::Func(name, args) => {
            let parts: Vec<&[Tok]> = split(args, &Tok::Comma).collect();
            let (first, rest) = parts.split_first()?;
            match &**name {
                "linear-gradient" => {
                    let degrees = whole(first, |c| match c.word(&["to"]) {
                        Some(_) => Some(match c.next()?.ident()? {
                            "top" => 0.0,
                            "right" => 90.0,
                            "bottom" => 180.0,
                            "left" => 270.0,
                            _ => return None,
                        }),
                        None => c.angle(),
                    });
                    Some(Picture::Gradient(match degrees {
                        Some(degrees) => Gradient::Linear {
                            degrees,
                            stops: stops(rest)?,
                        },
                        None => Gradient::Linear {
                            degrees: 180.0,
                            stops: stops(&parts)?,
                        },
                    }))
                }
                "radial-gradient" => {
                    let center = whole(first, |c| {
                        let shape = c.word(&["ellipse"]);
                        let extent = c.word(&["farthest-corner"]);
                        match c.word(&["at"]) {
                            Some(_) => position(c),
                            None => shape.or(extent).map(|_| [Len::HALF; 2]),
                        }
                    });
                    Some(Picture::Gradient(match center {
                        Some(center) => Gradient::Radial {
                            center,
                            stops: stops(rest)?,
                        },
                        None => Gradient::Radial {
                            center: [Len::HALF; 2],
                            stops: stops(&parts)?,
                        },
                    }))
                }
                _ => None,
            }
        }
        _ => None,
    })
}

fn blend(c: &mut Cur<'_>) -> Option<BlendMode> {
    Some(match c.next()?.ident()? {
        "normal" => BlendMode::SourceOver,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        "plus-lighter" => BlendMode::Plus,
        _ => return None,
    })
}

/// Space-separated functions, or `none`.
fn functions<T>(toks: &[Tok], read: impl Fn(&str, &[Tok]) -> Option<T>) -> Option<Vec<T>> {
    let mut c = Cur(toks);
    if c.word(&["none"]).is_some() {
        return c.done().then(Vec::new);
    }
    let mut out = Vec::new();
    while let Some(t) = c.next() {
        let Tok::Func(name, args) = t else {
            return None;
        };
        out.push(read(name, args)?);
    }
    (1..=MAX_LIST).contains(&out.len()).then_some(out)
}

fn filter(name: &str, args: &[Tok]) -> Option<Filter> {
    let mut c = Cur(args);
    let mut ratio = |most: f32| match c.done() {
        true => Some(1.0),
        false => c.ratio().filter(|v| *v >= 0.0).map(|v| v.min(most)),
    };
    let out = match name {
        "grayscale" => Filter::Grayscale(ratio(1.0)?),
        "sepia" => Filter::Sepia(ratio(1.0)?),
        "invert" => Filter::Invert(ratio(1.0)?),
        "opacity" => Filter::Opacity(ratio(1.0)?),
        "saturate" => Filter::Saturate(ratio(1e4)?),
        "brightness" => Filter::Brightness(ratio(1e4)?),
        "contrast" => Filter::Contrast(ratio(1e4)?),
        "hue-rotate" => Filter::HueRotate(if c.done() { 0.0 } else { c.angle()? }),
        "blur" => Filter::Blur(if c.done() { 0.0 } else { blur(&mut c)? }),
        "drop-shadow" => {
            let before = color(&mut c);
            let (x, y) = (px(&mut c)?, px(&mut c)?);
            let blur = if matches!(c.peek(), Some(Tok::Dim(..) | Tok::Num(_))) {
                blur(&mut c)?
            } else {
                0.0
            };
            let color = before.or_else(|| color(&mut c)).unwrap_or(Rgba {
                a: 1.0,
                ..Rgba::default()
            });
            Filter::Shadow { x, y, blur, color }
        }
        _ => return None,
    };
    c.done().then_some(out)
}

fn px(c: &mut Cur<'_>) -> Option<f32> {
    c.len().filter(|l| l.pct == 0.0).map(|l| l.px)
}

fn blur(c: &mut Cur<'_>) -> Option<f32> {
    px(c).filter(|v| (0.0..=MAX_BLUR).contains(v))
}

fn transform(name: &str, args: &[Tok]) -> Option<Transform> {
    let one = |i: usize| split(args, &Tok::Comma).nth(i);
    let count = split(args, &Tok::Comma).count();
    let len = |i: usize| whole(one(i)?, Cur::len);
    let number = |i: usize| whole(one(i)?, Cur::ratio);
    let angle = |i: usize| whole(one(i)?, Cur::angle);
    let z = |i: usize| len(i).filter(|l| l.pct == 0.0).map(|l| l.px);
    let (out, takes) = match name {
        "translate" => (
            Transform::Translate(len(0)?, if count > 1 { len(1)? } else { Len::ZERO }, 0.0),
            1..=2,
        ),
        "translatex" => (Transform::Translate(len(0)?, Len::ZERO, 0.0), 1..=1),
        "translatey" => (Transform::Translate(Len::ZERO, len(0)?, 0.0), 1..=1),
        "translatez" => (Transform::Translate(Len::ZERO, Len::ZERO, z(0)?), 1..=1),
        "translate3d" => (Transform::Translate(len(0)?, len(1)?, z(2)?), 3..=3),
        "scale" => (
            Transform::Scale(number(0)?, number(if count > 1 { 1 } else { 0 })?, 1.0),
            1..=2,
        ),
        "scalex" => (Transform::Scale(number(0)?, 1.0, 1.0), 1..=1),
        "scaley" => (Transform::Scale(1.0, number(0)?, 1.0), 1..=1),
        "scalez" => (Transform::Scale(1.0, 1.0, number(0)?), 1..=1),
        "scale3d" => (Transform::Scale(number(0)?, number(1)?, number(2)?), 3..=3),
        "rotate" | "rotatez" => (Transform::RotateZ(angle(0)?), 1..=1),
        "rotatex" => (Transform::RotateX(angle(0)?), 1..=1),
        "rotatey" => (Transform::RotateY(angle(0)?), 1..=1),
        "skew" => (
            Transform::Skew(angle(0)?, if count > 1 { angle(1)? } else { 0.0 }),
            1..=2,
        ),
        "skewx" => (Transform::Skew(angle(0)?, 0.0), 1..=1),
        "skewy" => (Transform::Skew(0.0, angle(0)?), 1..=1),
        "matrix" => (
            Transform::Matrix([
                number(0)?,
                number(1)?,
                number(2)?,
                number(3)?,
                number(4)?,
                number(5)?,
            ]),
            6..=6,
        ),
        _ => return None,
    };
    takes.contains(&count).then_some(out)
}

fn timing(c: &mut Cur<'_>) -> Option<Timing> {
    c.take(|c| {
        Some(match c.next()? {
            Tok::Ident(name) => match &**name {
                "linear" => Timing::LINEAR,
                "ease" => Timing::EASE,
                "ease-in" => Timing::Bezier(0.42, 0.0, 1.0, 1.0),
                "ease-out" => Timing::Bezier(0.0, 0.0, 0.58, 1.0),
                "ease-in-out" => Timing::Bezier(0.42, 0.0, 0.58, 1.0),
                "step-start" => Timing::Steps {
                    count: 1.0,
                    start: true,
                },
                "step-end" => Timing::Steps {
                    count: 1.0,
                    start: false,
                },
                _ => return None,
            },
            Tok::Func(name, args) if &**name == "steps" => {
                let mut parts = split(args, &Tok::Comma);
                let count =
                    whole(parts.next()?, Cur::number).filter(|n| (1.0..=65536.0).contains(n))?;
                let start = match parts.next() {
                    None => false,
                    Some(p) => whole(p, |c| c.word(&["start", "end", "jump-start", "jump-end"]))?
                        .ends_with("start"),
                };
                parts.next().is_none().then_some(Timing::Steps {
                    count: count.round(),
                    start,
                })?
            }
            Tok::Func(name, args) if &**name == "cubic-bezier" => match *list(args, Cur::number)? {
                [x1, y1, x2, y2] if (0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2) => {
                    Timing::Bezier(x1, y1.clamp(-10.0, 10.0), x2, y2.clamp(-10.0, 10.0))
                }
                _ => return None,
            },
            _ => return None,
        })
    })
}

fn iterations(c: &mut Cur<'_>) -> Option<f32> {
    match c.word(&["infinite"]) {
        Some(_) => Some(f32::INFINITY),
        None => c.number().filter(|n| *n >= 0.0),
    }
}

fn direction(c: &mut Cur<'_>) -> Option<Direction> {
    let word = c.word(&["normal", "reverse", "alternate", "alternate-reverse"])?;
    Some(Direction {
        reverse: word.ends_with("reverse"),
        alternate: word.starts_with("alternate"),
    })
}

fn fill(c: &mut Cur<'_>) -> Option<Fill> {
    let word = c.word(&["none", "forwards", "backwards", "both"])?;
    Some(Fill {
        before: matches!(word, "backwards" | "both"),
        after: matches!(word, "forwards" | "both"),
    })
}

fn running(c: &mut Cur<'_>) -> Option<bool> {
    c.word(&["running", "paused"]).map(|w| w == "running")
}

fn animation_name(c: &mut Cur<'_>) -> Option<String> {
    c.take(|c| match c.next()? {
        Tok::Ident(name) | Tok::Str(name) => Some(name.to_string()),
        _ => None,
    })
}

fn animation(toks: &[Tok]) -> Option<Vec<Value>> {
    let (mut names, mut durations, mut delays, mut timings) = (vec![], vec![], vec![], vec![]);
    let (mut counts, mut directions, mut fills, mut running_) = (vec![], vec![], vec![], vec![]);
    for part in split(toks, &Tok::Comma).take(MAX_LIST) {
        let mut c = Cur(part);
        let (mut name, mut duration, mut delay) = (None, None, None);
        let (mut ease, mut count, mut dir, mut fill_, mut run) = (None, None, None, None, None);
        while !c.done() {
            fn once<T>(slot: &mut Option<T>, value: Option<T>) -> bool {
                let set = slot.is_none() && value.is_some();
                if set {
                    *slot = value;
                }
                set
            }
            let read = if duration.is_none() {
                once(&mut duration, c.time().filter(|v| *v >= 0.0))
            } else {
                once(&mut delay, c.time())
            } || (ease.is_none() && once(&mut ease, timing(&mut c)))
                || (count.is_none() && once(&mut count, iterations(&mut c)))
                || (dir.is_none() && once(&mut dir, direction(&mut c)))
                || (fill_.is_none() && once(&mut fill_, fill(&mut c)))
                || (run.is_none() && once(&mut run, running(&mut c)))
                || (name.is_none() && once(&mut name, animation_name(&mut c)));
            if !read {
                return None;
            }
        }
        names.push(name.unwrap_or_else(|| "none".to_owned()));
        durations.push(duration.unwrap_or(0.0));
        delays.push(delay.unwrap_or(0.0));
        timings.push(ease.unwrap_or(Timing::EASE));
        counts.push(count.unwrap_or(1.0));
        directions.push(dir.unwrap_or(Direction {
            reverse: false,
            alternate: false,
        }));
        fills.push(fill_.unwrap_or(Fill {
            before: false,
            after: false,
        }));
        running_.push(run.unwrap_or(true));
    }
    Some(vec![
        Value::AnimationName(names),
        Value::AnimationDuration(durations),
        Value::AnimationDelay(delays),
        Value::AnimationTiming(timings),
        Value::AnimationCount(counts),
        Value::AnimationDirection(directions),
        Value::AnimationFill(fills),
        Value::AnimationRunning(running_),
    ])
}

fn background(toks: &[Tok]) -> Option<Vec<Value>> {
    let (mut images, mut positions, mut sizes, mut repeats) = (vec![], vec![], vec![], vec![]);
    let mut under = None;
    let layers = split(toks, &Tok::Comma).count();
    if layers > MAX_LIST {
        return None;
    }
    for (i, part) in split(toks, &Tok::Comma).enumerate() {
        let mut c = Cur(part);
        let (mut image, mut at, mut size_, mut rep) = (None, None, None, None);
        while !c.done() {
            if image.is_none()
                && let Some(p) = picture(&mut c)
            {
                image = Some(p);
            } else if rep.is_none()
                && let Some(r) = repeat(&mut c)
            {
                rep = Some(r);
            } else if at.is_none()
                && let Some(p) = position(&mut c)
            {
                at = Some(p);
                if c.take(|c| (*c.next()? == Tok::Delim('/')).then_some(()))
                    .is_some()
                {
                    size_ = Some(size(&mut c)?);
                }
            } else if i + 1 == layers && under.is_none() {
                under = Some(color(&mut c)?);
            } else {
                return None;
            }
        }
        images.push(image.unwrap_or(Picture::None));
        positions.push(at.unwrap_or([Len::ZERO; 2]));
        sizes.push(size_.unwrap_or(Size::Given([None; 2])));
        repeats.push(rep.unwrap_or((true, true)));
    }
    Some(vec![
        Value::BackgroundImage(images),
        Value::BackgroundPosition(positions),
        Value::BackgroundSize(sizes),
        Value::BackgroundRepeat(repeats),
        Value::BackgroundColor(under.unwrap_or_default()),
        Value::BackgroundBlend(vec![BlendMode::SourceOver]),
    ])
}

fn polygon(toks: &[Tok]) -> Option<Vec<[Len; 2]>> {
    let mut c = Cur(toks);
    if c.word(&["none"]).is_some() {
        return c.done().then(Vec::new);
    }
    let Tok::Func(name, args) = c.next()? else {
        return None;
    };
    if &**name != "polygon" || !c.done() {
        return None;
    }
    let points = list(args, |c| Some([c.len()?, c.len()?]))?;
    // Clips are convex; judged on a box of an emote's usual size.
    let at: Vec<(f32, f32)> = points
        .iter()
        .map(|[x, y]| (x.of(32.0), y.of(32.0)))
        .collect();
    let next = |n: usize| at.iter().cycle().skip(n).take(at.len());
    let turns = || {
        at.iter()
            .zip(next(1))
            .zip(next(2))
            .map(|((a, b), c)| (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0))
    };
    let convex = turns().all(|t| t >= 0.0) || turns().all(|t| t <= 0.0);
    (points.len() >= 3 && convex).then_some(points)
}

/// The values a declaration sets, or none if this crate can't read it.
fn property(name: &str, toks: &[Tok]) -> Option<Vec<Value>> {
    let one = |v: Value| Some(vec![v]);
    let len = || whole(toks, Cur::len);
    let positive = || len().filter(|l| l.px >= 0.0 && l.pct >= 0.0);
    let side = || {
        whole(toks, |c| match c.word(&["auto"]) {
            Some(_) => Some(None),
            None => c.len().map(Some),
        })
    };
    // Top, right, bottom and left of one to four values.
    let sides = |auto: bool| {
        let mut c = Cur(toks);
        let mut next = || match auto && c.word(&["auto"]).is_some() {
            true => Some(Len::ZERO),
            false => c.len(),
        };
        let top = next()?;
        let right = next();
        let bottom = next();
        let left = next();
        c.done().then(|| {
            (
                top,
                right.unwrap_or(top),
                bottom.unwrap_or(top),
                left.or(right).unwrap_or(top),
            )
        })
    };
    match name {
        "top" => one(Value::Top(side()?)),
        "right" => one(Value::Right(side()?)),
        "bottom" => one(Value::Bottom(side()?)),
        "left" => one(Value::Left(side()?)),
        "width" => one(Value::Width(side()?)),
        "height" => one(Value::Height(side()?)),
        "min-width" => one(Value::MinWidth(positive()?)),
        "margin-top" => one(Value::MarginTop(len()?)),
        "margin-right" => one(Value::MarginRight(len()?)),
        "margin-bottom" => one(Value::MarginBottom(len()?)),
        "margin-left" => one(Value::MarginLeft(len()?)),
        "margin" => sides(true).map(|(t, r, b, l)| {
            vec![
                Value::MarginTop(t),
                Value::MarginRight(r),
                Value::MarginBottom(b),
                Value::MarginLeft(l),
            ]
        }),
        "padding-top" => one(Value::PaddingTop(positive()?)),
        "padding-right" => one(Value::PaddingRight(positive()?)),
        "padding-bottom" => one(Value::PaddingBottom(positive()?)),
        "padding-left" => one(Value::PaddingLeft(positive()?)),
        "padding" => sides(false).map(|(t, r, b, l)| {
            vec![
                Value::PaddingTop(t),
                Value::PaddingRight(r),
                Value::PaddingBottom(b),
                Value::PaddingLeft(l),
            ]
        }),
        "box-sizing" => one(Value::BorderBox(
            whole(toks, |c| c.word(&["content-box", "border-box"]))? == "border-box",
        )),
        "position" => one(Value::Absolute(
            whole(toks, |c| c.word(&["relative", "absolute"]))? == "absolute",
        )),
        "overflow" => one(Value::Clipped(
            whole(toks, |c| c.word(&["visible", "hidden", "clip"]))? != "visible",
        )),
        "z-index" => one(Value::ZIndex(whole(toks, |c| match c.word(&["auto"]) {
            Some(_) => Some(None),
            None => c.number().map(|n| Some(n as i32)),
        })?)),
        "font-size" => one(Value::FontSize(
            whole(toks, px).filter(|v| (0.0..=256.0).contains(v))?,
        )),
        "line-height" => one(Value::LineHeight(whole(toks, |c| {
            if c.word(&["normal"]).is_some() {
                return Some(LineHeight::Normal);
            }
            match c.number() {
                Some(n) => (0.0..=64.0).contains(&n).then_some(LineHeight::Times(n)),
                None => px(c).filter(|v| *v >= 0.0).map(LineHeight::Px),
            }
        })?)),
        "color" => one(Value::Color(whole(toks, color)?)),
        "content" => one(Value::Content(whole(toks, |c| match c.next()? {
            Tok::Str(s) if s.len() <= 64 => Some(Some(s.to_string())),
            Tok::Ident(none) if matches!(&**none, "none" | "normal") => Some(None),
            _ => None,
        })?)),
        "background-image" => one(Value::BackgroundImage(list(toks, picture)?)),
        "background-position" => one(Value::BackgroundPosition(list(toks, position)?)),
        "background-size" => one(Value::BackgroundSize(list(toks, size)?)),
        "background-repeat" => one(Value::BackgroundRepeat(list(toks, repeat)?)),
        "background-color" => one(Value::BackgroundColor(whole(toks, color)?)),
        "background-blend-mode" => one(Value::BackgroundBlend(list(toks, blend)?)),
        "background" => background(toks),
        "mask-image" | "-webkit-mask-image" => one(Value::MaskImage(list(toks, picture)?)),
        "mask-position" | "-webkit-mask-position" => {
            one(Value::MaskPosition(list(toks, position)?))
        }
        "mask-size" | "-webkit-mask-size" => one(Value::MaskSize(list(toks, size)?)),
        "mask-repeat" | "-webkit-mask-repeat" => one(Value::MaskRepeat(list(toks, repeat)?)),
        "clip-path" => one(Value::ClipPath(Outline(polygon(toks)?))),
        "filter" => one(Value::Filter(functions(toks, filter)?)),
        "mix-blend-mode" => one(Value::Blend(whole(toks, blend)?)),
        "isolation" => one(Value::Isolated(
            whole(toks, |c| c.word(&["auto", "isolate"]))? == "isolate",
        )),
        "transform" => one(Value::Transform(functions(toks, transform)?)),
        "transform-origin" => one(Value::TransformOrigin(whole(toks, position)?)),
        "opacity" => one(Value::Opacity(whole(toks, Cur::ratio)?.clamp(0.0, 1.0))),
        "visibility" => one(Value::Visibility(Visible(
            whole(toks, |c| c.word(&["visible", "hidden"]))? == "visible",
        ))),
        "animation" => animation(toks),
        "animation-name" => one(Value::AnimationName(list(toks, animation_name)?)),
        "animation-duration" => one(Value::AnimationDuration(list(toks, |c| {
            c.time().filter(|v| *v >= 0.0)
        })?)),
        "animation-delay" => one(Value::AnimationDelay(list(toks, Cur::time)?)),
        "animation-timing-function" => one(Value::AnimationTiming(list(toks, timing)?)),
        "animation-iteration-count" => one(Value::AnimationCount(list(toks, iterations)?)),
        "animation-direction" => one(Value::AnimationDirection(list(toks, direction)?)),
        "animation-fill-mode" => one(Value::AnimationFill(list(toks, fill)?)),
        "animation-play-state" => one(Value::AnimationRunning(list(toks, running)?)),
        _ => None,
    }
}
