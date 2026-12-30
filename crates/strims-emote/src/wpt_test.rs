// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The web platform tests' interpolation tables, which hack/emote-compare/wpt.py
//! copies.

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use crate::css::Sheet;
use crate::geom::{Matrix, flatten};
use crate::style::{Style, Value};
use crate::value::{Body, Corners, Filter, Len, Outline, Rgba, Size};

/// The values a declaration sets, none if this crate doesn't read it.
fn read(property: &str, css: &str) -> Option<Vec<Value>> {
    let css = format!(".this {{ {property}: {css} }}");
    let sheet = Sheet::scoped(&css, &"m".into(), &Default::default()).ok()?;
    let decls = sheet.rules.first()?.decls.iter();
    let values: Option<Vec<Value>> = decls
        .map(|d| match &d.body {
            Body::Set(v) => Some(v.clone()),
            Body::Initial(p) => Some(Style::default().get(*p)),
            _ => None,
        })
        .collect();
    values.filter(|v| !v.is_empty())
}

/// What this crate leaves out: a property and a part of the table's values,
/// which every table that isn't met has.
const EXCEPTIONS: &[(&str, &str, &str)] = &[
    ("*", "neutral", "names no value"),
    ("*", "inherit", "its parent's value is the page's"),
    ("transform", "perspective(", "not read"),
    ("transform", "rotate3d(", "not read"),
    ("transform", "matrix3d(", "not read"),
    ("transform", "em)", "em outside font sizes isn't read"),
    (
        "transform",
        "rotateX(0deg) -> rotateY(",
        "turns about two axes swap halfway",
    ),
    (
        "transform",
        "rotateX(90deg) translateX(100px) -> rotateY(",
        "turns about two axes swap halfway",
    ),
    (
        "transform",
        "-> rotateZ(0deg)",
        "turns about two axes swap halfway",
    ),
    ("transform-origin", " 5px", "depth isn't read"),
    ("filter", "mm)", "mm and cm aren't read"),
    ("filter", "currentcolor", "not read"),
    (
        "filter",
        "drop-shadow(0px 0px) ->",
        "a shadow with no colour is black",
    ),
    (
        "filter",
        "#00FF00",
        "the test's own expectation is unclosed",
    ),
    ("background-color", "currentcolor", "not read"),
    (
        "background-position",
        "top 0px left 0px",
        "offsets from named edges aren't read",
    ),
    ("clip-path", "circle(", "not read"),
    ("clip-path", "ellipse(", "not read"),
    ("clip-path", "nonzero", "fill rules aren't read"),
    ("clip-path", "evenodd", "fill rules aren't read"),
    (
        "clip-path",
        "polygon(10px 20%, 30px 40%)",
        "a polygon of two points isn't read",
    ),
    (
        "mask-position",
        "top 0px left 0px",
        "offsets from named edges aren't read",
    ),
    (
        "clip-path",
        "polygon(round",
        "a polygon's round corners aren't read",
    ),
    ("box-shadow", "inset", "not read"),
    ("box-shadow", "color(", "not read"),
    ("box-shadow", "currentColor", "not read"),
    (
        "box-shadow",
        "black -> -15px -10px 25px -4px;",
        "a shadow with no colour isn't read",
    ),
    (
        "border-top-left-radius",
        "",
        "only read for all corners at once",
    ),
];

#[test]
fn values_mix_as_the_web_platform_tests_say() {
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../tests/data/wpt/interpolation.json")).unwrap();
    let mut used = vec![false; EXCEPTIONS.len()];
    let mut wrong = Vec::new();
    let mut met = 0;
    for t in data["tests"].as_array().unwrap() {
        let word = |k: &str| t[k].as_str().unwrap();
        let (property, from, to) = (word("property"), word("from"), word("to"));
        let at = t["at"].as_array().unwrap();
        let ends = (read(property, from), read(property, to));
        let miss = at.iter().find_map(|at| {
            let (x, expect) = (at[0].as_f64().unwrap() as f32, at[1].as_str().unwrap());
            let (Some(from), Some(to)) = &ends else {
                return Some("isn't read".to_owned());
            };
            let got: Vec<_> = from.iter().zip(to).map(|(a, b)| a.lerp(b, x)).collect();
            let near = read(property, expect).is_some_and(|e| {
                e.len() == got.len() && got.iter().zip(&e).all(|(g, e)| near(g, e))
            });
            (!near).then(|| format!("at {x} is {got:?}, not {expect}"))
        });
        let table = format!("{from} -> {to};");
        let mut excused = false;
        for (used, &(p, part, _)) in used.iter_mut().zip(EXCEPTIONS) {
            let expects = || at.iter().any(|a| a[1].as_str().unwrap().contains(part));
            if (p == "*" || p == property) && (table.contains(part) || expects()) {
                excused = true;
                *used = true;
            }
        }
        match (miss, excused) {
            (None, false) => met += 1,
            (Some(_), true) => {}
            (None, true) => wrong.push(format!("{property}: {table} is met: drop its exception")),
            (Some(miss), false) => wrong.push(format!("{property}: {table} {miss}")),
        }
    }
    assert!(wrong.is_empty(), "{met} met\n{}", wrong.join("\n"));
    let idle: Vec<_> = EXCEPTIONS.iter().zip(&used).filter(|(_, u)| !**u).collect();
    assert!(idle.is_empty(), "these excuse nothing: {idle:?}");
    assert_eq!(met, 117);
}

/// Every number in a value, with what kind of thing they are.
fn numbers(v: &Value) -> (String, Vec<f32>) {
    let len = |l: &Len| [l.px, l.pct * 100.0];
    let color = |c: &Rgba| {
        [
            c.r * 255.0 * c.a,
            c.g * 255.0 * c.a,
            c.b * 255.0 * c.a,
            c.a * 255.0,
        ]
    };
    match v {
        Value::Transform(list) => {
            let Matrix { a, b, c, d, e, f } = flatten(list, 100.0, 100.0);
            ("matrix".into(), vec![a, b, c, d, e, f])
        }
        Value::Filter(list) => {
            let mut kinds = String::new();
            let mut out = Vec::new();
            for f in list {
                kinds += format!("{f:?}").split(['(', ' ']).next().unwrap();
                match f {
                    Filter::Shadow {
                        x,
                        y,
                        blur,
                        color: c,
                    } => {
                        out.extend([*x, *y, *blur]);
                        out.extend(color(c));
                    }
                    Filter::Blur(n) | Filter::HueRotate(n) => out.push(*n),
                    Filter::Grayscale(n)
                    | Filter::Sepia(n)
                    | Filter::Saturate(n)
                    | Filter::Invert(n)
                    | Filter::Brightness(n)
                    | Filter::Contrast(n)
                    | Filter::Opacity(n) => out.push(n * 100.0),
                }
            }
            (kinds, out)
        }
        Value::BackgroundColor(c) => ("color".into(), color(c).to_vec()),
        Value::Opacity(n) => ("opacity".into(), vec![n * 100.0]),
        Value::TransformOrigin(p) => ("point".into(), p.iter().map(|l| l.of(50.0)).collect()),
        Value::ClipPath(Outline::Polygon(list)) => (
            "points".into(),
            list.iter().flatten().flat_map(len).collect(),
        ),
        Value::ClipPath(Outline::Inset(sides, Corners(round))) => (
            "inset".into(),
            sides
                .iter()
                .chain(round.iter().flatten())
                .flat_map(len)
                .collect(),
        ),
        Value::ClipPath(Outline::None) => ("none".into(), Vec::new()),
        Value::BorderRadius(Corners(round)) => (
            "corners".into(),
            round.iter().flatten().flat_map(len).collect(),
        ),
        Value::BoxShadow(list) => (
            "shadows".into(),
            list.iter()
                .flat_map(|c| {
                    let [r, g, b, a] = color(&c.color);
                    let places = [c.x, c.y, c.blur, c.spread].map(|v| v * 100.0);
                    places.into_iter().chain([r, g, b, a])
                })
                .collect(),
        ),
        Value::BackgroundPositionX(list)
        | Value::BackgroundPositionY(list)
        | Value::MaskPositionX(list)
        | Value::MaskPositionY(list) => ("places".into(), list.iter().flat_map(len).collect()),
        Value::BackgroundSize(list) => {
            let mut kinds = String::new();
            let mut out = Vec::new();
            for s in list {
                match s {
                    Size::Given(sides) => {
                        for side in sides {
                            kinds += if side.is_some() { "l" } else { "auto" };
                            out.extend(side.iter().flat_map(len));
                        }
                    }
                    s => kinds += &format!("{s:?}"),
                }
            }
            (kinds, out)
        }
        v => panic!("no numbers for {v:?}"),
    }
}

fn near(a: &Value, b: &Value) -> bool {
    let ((ka, a), (kb, b)) = (numbers(a), numbers(b));
    // The tests round colours to whole steps of 255.
    let tolerance = if ka == "color" || ka == "shadows" {
        0.51
    } else {
        0.02
    };
    ka == kb
        && a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(a, b)| (a - b).abs() <= tolerance + b.abs() * 1e-3)
}
