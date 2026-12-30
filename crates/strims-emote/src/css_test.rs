// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::style::Value;
use crate::value::{Body, Filter, Len, Transform};

fn read(css: &str) -> Result<Sheet, SheetError> {
    let image = crate::Image::from_rgba(1, 1, vec![0; 4]).unwrap();
    Sheet::scoped(css, &"m".into(), &[("a.png".to_owned(), image)].into())
}

fn path(classes: &[&str]) -> Vec<Element> {
    classes
        .iter()
        .map(|c| Element {
            classes: c.split(' ').map(Into::into).collect(),
            hover: false,
        })
        .collect()
}

fn values(css: &str) -> Vec<Value> {
    let sheet = read(&format!(".this {{ {css} }}")).unwrap();
    let decls = sheet.rules[0].decls.iter();
    decls
        .filter_map(|d| match &d.body {
            Body::Set(v) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn sheets_the_web_refuses_are_refused() {
    for css in [
        "body { color: red }",
        ".this, .other { color: red }",
        "* { color: red }",
        "#chat .this { color: red }",
        ":hover.this { color: red }",
        "@keyframes a { from { top: 0 } to { top: 1px } }",
    ] {
        assert_eq!(read(css).unwrap_err(), SheetError::Selector, "{css}");
    }
    for css in [
        ".this { position: fixed }",
        ".this { POSITION: sticky }",
        ".this { position: static }",
        ".this { --p: fixed; position: var(--p) }",
    ] {
        assert_eq!(read(css).unwrap_err(), SheetError::Position, "{css}");
    }
    for css in [
        ".this { background: url(https://example.com/a.png) }",
        ".this { background: url('b.png') }",
        ".this { background-image: image-set('b.png' 1x) }",
        ".this { --i: url(b.png) }",
        "@keyframes a { 0% { background-image: url(b.png) } }",
    ] {
        assert!(matches!(read(css), Err(SheetError::Asset(_))), "{css}");
    }
}

#[test]
fn sheets_are_bounded() {
    assert_eq!(
        read(&" ".repeat(MAX_CSS_BYTES + 1)).unwrap_err(),
        SheetError::TooLong
    );
    assert_eq!(
        read(&".this{}".repeat(MAX_RULES + 1)).unwrap_err(),
        SheetError::TooComplex
    );
    assert_eq!(
        read(&format!(".this {{ width: {}", "calc(".repeat(1000))).unwrap_err(),
        SheetError::TooComplex
    );
    assert_eq!(
        read(&"a ".repeat(MAX_TOKENS)).unwrap_err(),
        SheetError::TooComplex
    );
}

fn select(css: &str) -> Selector {
    let mut rules = read(&format!("{css} {{}}")).unwrap().rules;
    assert_eq!(rules.len(), 1, "{css}");
    rules.remove(0).selectors.remove(0)
}

#[test]
fn selectors_match_and_weigh_as_in_css() {
    let mut own = path(&["m root", "x", "chat__emote y"]);
    own[1].hover = true;
    let family = Family([path(&["b root", "b2", "z"]), own, path(&["a root", "a2 z"])]);
    // Which of the emote's own elements, from the outermost.
    for (css, hits, specificity) in [
        (".this", 0b001, (1, 1, 0)),
        (".this .y", 0b100, (1, 2, 0)),
        (".this *", 0b110, (1, 1, 0)),
        (".this > .y", 0, (1, 2, 0)),
        (".this > .x > .y", 0b100, (1, 3, 0)),
        (".this.root .y", 0b100, (1, 3, 0)),
        (".this .y.z", 0, (1, 3, 0)),
        (".this .y:hover", 0, (1, 3, 0)),
        (".this :hover .y", 0b100, (1, 3, 0)),
        (".this .y::after", 0b100, (1, 2, 1)),
        (".this:not(.x)", 0b001, (1, 2, 0)),
        (".this :not(.x, .x .q.q)", 0b100, (1, 4, 0)),
        (".this :not(.this .x)", 0b100, (1, 3, 0)),
        (".this :not(.this > .y)", 0b110, (1, 3, 0)),
        (".this:has(.y)", 0b001, (1, 2, 0)),
        (".this:has(> .y)", 0, (1, 2, 0)),
        (".this:has(> .x > .y, .nowhere)", 0b001, (1, 3, 0)),
        (".this:has(.b)", 0, (1, 2, 0)),
        (".this:has(+ .a)", 0b001, (1, 2, 0)),
        (".this:has(+ .a .z)", 0b001, (1, 3, 0)),
        (".this:has(+ .b)", 0, (1, 2, 0)),
        (".this:not(:has(+ .a))", 0, (1, 2, 0)),
        (".this :has(+ .a)", 0, (1, 2, 0)),
        (".this :has(+ .a2)", 0, (1, 2, 0)),
        (".this + .root", 0, (1, 2, 0)),
        (".b + .root:has(+ .this)", 0, (1, 3, 0)),
    ] {
        let s = select(css);
        assert_eq!(
            (s.find(&family), s.specificity),
            (hits, specificity),
            "{css}"
        );
    }
    // The same family from the elements either side.
    let Family([before, own, after]) = family;
    for (css, first, last) in [
        (".this + .a", 0, 0b01),
        (".this + .a .z", 0, 0b10),
        (".this .y + .a", 0, 0),
        (".b:has(+ .this)", 0b001, 0),
        (".b:has(+ .this .y) .z", 0b100, 0),
        (".b:has(+ .this + .a)", 0, 0),
        ("*:has(+ .this)", 0b001, 0),
        (".root:has(+ .this)", 0b001, 0),
    ] {
        let s = select(css);
        let to_first = Family([Vec::new(), before.clone(), own.clone()]);
        let to_last = Family([own.clone(), after.clone(), Vec::new()]);
        assert_eq!(
            (s.find(&to_first), s.find(&to_last)),
            (first, last),
            "{css}"
        );
    }
}

#[test]
fn selectors_are_the_webs() {
    let list: BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("../tests/data/selectors.json")).unwrap();
    for css in &list["accepted"] {
        assert!(read(&format!("{css} {{}}")).is_ok(), "{css}");
    }
    for css in &list["refused"] {
        let refused = read(&format!("{css} {{}}")).unwrap_err();
        assert!(
            matches!(refused, SheetError::Selector | SheetError::Malformed),
            "{css}"
        );
    }
}

#[test]
fn sheets_are_accepted_and_refused_as_on_the_web() {
    let list: BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("../tests/data/sheets.json")).unwrap();
    for css in &list["accepted"] {
        assert!(read(css).is_ok(), "{css}");
    }
    for css in &list["refused"] {
        assert!(read(css).is_err(), "{css}");
    }
}

#[test]
fn a_long_selector_costs_no_more_than_its_length() {
    // Every way to place five ancestors among sixty would never end.
    let deep = Family([Vec::new(), path(&["m"; 60]), Vec::new()]);
    let sheet = read(&".this .this .this .this .nowhere .this {}".repeat(MAX_RULES)).unwrap();
    let nested = select(".this:has(.this:not(.this .this .this .this .nowhere .this) .nowhere)");
    assert_eq!(nested.find(&deep), 0);
    assert!(sheet.rules.iter().all(|r| r.selectors[0].find(&deep) == 0));
    let wide = format!(".this{} {{}}", ".this".repeat(MAX_SIMPLES));
    assert_eq!(read(&wide).unwrap_err(), SheetError::TooComplex);
}

#[test]
fn what_is_not_drawn_is_named() {
    let sheet = read(
        "@charset 'x'; @media print { .this { top: 0 } } .this::marker { top: 0 }
         .this { width: 3em; float: left; --ok: 1; pointer-events: none; filter: url(a.png); left: 1px }",
    )
    .unwrap();
    assert_eq!(
        sheet.unsupported,
        ["@charset", "@media", "filter", "float", "selector", "width"]
    );
    assert_eq!(sheet.rules.len(), 1);
}

#[test]
fn values_are_read() {
    let len = |px, pct| Len { px, pct };
    assert_eq!(
        values("left: calc(100% - 2 * (3px + 1px))"),
        [Value::Left(Some(len(-8.0, 1.0)))]
    );
    assert_eq!(
        values("left: max(2px, 5px, 1px)"),
        [Value::Left(Some(len(5.0, 0.0)))]
    );
    assert_eq!(values("left: max(50%, 5px)"), []);
    assert_eq!(values("left: calc(1px / 0)"), []);
    assert_eq!(values("left: 1e30px"), []);
    assert_eq!(
        values("transform: translate(10%, 2px) rotate(0.25turn) scale(2)"),
        [Value::Transform(vec![
            Transform::Translate(len(0.0, 0.1), len(2.0, 0.0), 0.0),
            Transform::RotateZ(90.0),
            Transform::Scale(2.0, 2.0, 1.0),
        ])]
    );
    assert_eq!(values("transform: rotate(1deg, 2deg)"), []);
    assert_eq!(
        values("filter: blur(2px) contrast(50%)"),
        [Value::Filter(vec![
            Filter::Blur(2.0),
            Filter::Contrast(0.5)
        ])]
    );
    assert_eq!(values("filter: blur(1000px)"), []);
    assert_eq!(
        values("clip-path: polygon(0 0, 100% 0, 50% 10%, 50% 100%)"),
        []
    );
}

#[test]
fn a_sum_below_what_a_property_takes_is_its_least() {
    for (sum, least) in [
        ("border-radius: calc(-5px)", "border-radius: 0"),
        (
            "box-shadow: 0 0 calc(-5px) 4px red",
            "box-shadow: 0 0 0 4px red",
        ),
        ("filter: blur(calc(-1px))", "filter: blur(0)"),
        ("filter: contrast(calc(-1))", "filter: contrast(0)"),
        ("padding-top: calc(-1%)", "padding-top: 0"),
        ("animation-duration: calc(-1s)", "animation-duration: 0s"),
    ] {
        assert_eq!(values(sum), values(least), "{sum}");
        assert_eq!(values(sum).len(), 1, "{sum}");
    }
    for css in [
        "border-radius: -5px",
        "filter: blur(-1px)",
        "box-shadow: 0 0 -5px red",
    ] {
        assert_eq!(values(css), [], "{css}");
    }
}

#[test]
fn prefixed_sizes_and_radii_read_their_own_way() {
    for (prefixed, plain) in [
        (
            "-webkit-background-size: 10px, 5px auto",
            "background-size: 10px 10px, 5px auto",
        ),
        ("-webkit-background-size: cover", "background-size: cover"),
        ("-webkit-border-radius: 5px 6px", "border-radius: 5px / 6px"),
        ("-webkit-border-radius: 5px", "border-radius: 5px"),
        (
            "-webkit-border-radius: 1px 2px 3px",
            "border-radius: 1px 2px 3px",
        ),
        ("-webkit-mask-size: 10px", "mask-size: 10px"),
    ] {
        assert_eq!(values(prefixed), values(plain), "{prefixed}");
        assert_eq!(values(prefixed).len(), 1, "{prefixed}");
    }
}

#[test]
fn sums_are_worked_out() {
    for (css, px, pct) in [
        ("calc(1px + 2px * 3)", 7.0, 0.0),
        ("calc((1px + 2px) * 3)", 9.0, 0.0),
        ("calc(10px - 4px - 3px)", 3.0, 0.0),
        ("calc(12px / 2 / 3)", 2.0, 0.0),
        ("calc(2 * (3px + 10%))", 6.0, 0.2),
        ("calc(100% - 10px)", -10.0, 1.0),
        ("calc(calc(5px) + calc(2 * 1px))", 7.0, 0.0),
        ("calc(-1 * -4px)", 4.0, 0.0),
        ("max(3px, 1px + 4px, 2px)", 5.0, 0.0),
        ("min(3px, 1px + 4px)", 3.0, 0.0),
        ("calc(max(1px, 2px) * min(3, 4))", 6.0, 0.0),
    ] {
        assert_eq!(
            values(&format!("left: {css}")),
            [Value::Left(Some(Len { px, pct }))],
            "{css}"
        );
    }
    for css in [
        "calc(1px + 2)",
        "calc(1px * 2px)",
        "calc(1px / 0)",
        "calc(1 / 2px)",
        "calc(1px+2px)",
        "calc()",
        "calc(3)",
        "calc(1s)",
    ] {
        assert_eq!(values(&format!("left: {css}")), [], "{css}");
    }
}

#[test]
fn an_animation_shorthand_sorts_its_words() {
    let all = values("animation: spin linear 0.8s 3 reverse, 2s 100ms infinite other");
    assert!(all.contains(&Value::AnimationName(vec!["spin".into(), "other".into()])));
    assert!(all.contains(&Value::AnimationDuration(vec![800.0, 2000.0])));
    assert!(all.contains(&Value::AnimationDelay(vec![0.0, 100.0])));
    assert!(all.contains(&Value::AnimationCount(vec![3.0, f32::INFINITY])));
}
