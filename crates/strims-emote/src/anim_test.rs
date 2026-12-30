// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::css::{Element, Family, Part, Sheet};
use crate::style::{Sheets, compute};
use crate::value::{Len, Transform};

fn computed(css: &str) -> Computed {
    let class = "m".into();
    let sheet = Sheet::scoped(css, &class, &Default::default()).unwrap();
    let one = vec![Element {
        classes: vec![class],
        hover: false,
    }];
    let family = Family([Vec::new(), one, Vec::new()]);
    compute(&Sheets::new([&sheet], &family), 0, Part::Element, None, &[])
}

fn left(css: &str) -> impl Fn(Ms) -> f32 + use<> {
    let c = computed(&format!(
        ".this {{ left: 7px; {css} }} @keyframes a {{ 0% {{ left: 0px }} 100% {{ left: 100px }} }}"
    ));
    move |t| (c.at(t, t).left.unwrap_or(Len::ZERO).px * 100.0).round() / 100.0
}

#[test]
fn an_animation_runs_its_course() {
    let x = left("animation: a linear 1s 100ms 2.5");
    assert_eq!(
        [x(0.0), x(100.0), x(350.0), x(1350.0), x(2599.0), x(2600.0)],
        [7.0, 0.0, 25.0, 25.0, 49.9, 7.0]
    );
    let x = left("animation: a linear 1s -250ms infinite");
    assert_eq!([x(0.0), x(1000.0)], [25.0, 25.0]);
    let x = left("animation: a linear 1s 100ms 1 both");
    assert_eq!([x(0.0), x(5000.0)], [0.0, 100.0]);
    let x = left("animation: a linear 1s infinite alternate-reverse");
    assert_eq!([x(100.0), x(1100.0)], [90.0, 10.0]);
    let x = left("animation: a 1s infinite steps(4)");
    assert_eq!(
        [x(0.0), x(249.0), x(250.0), x(999.0)],
        [0.0, 0.0, 25.0, 75.0]
    );
    let x = left("animation: a linear 1s infinite paused");
    assert_eq!(x(600.0), 0.0);
}

#[test]
fn easing_matches_its_curve() {
    let x = left("animation: a 1s ease");
    // cubic-bezier(0.25, 0.1, 0.25, 1) at a half.
    assert!((x(500.0) - 80.24).abs() < 0.05, "{}", x(500.0));
}

#[test]
fn easings_match_their_definitions() {
    // The curve's height where it crosses `x`, by walking along it.
    let bezier = |[x1, y1, x2, y2]: [f64; 4], x: f64| {
        let along = |a: f64, b: f64, s: f64| {
            let r = 1.0 - s;
            3.0 * r * r * s * a + 3.0 * r * s * s * b + s.powi(3)
        };
        let near = |i: &u32| (along(x1, x2, f64::from(*i) / 2e4) - x).abs();
        let s = (0..=20_000)
            .min_by(|a, b| near(a).total_cmp(&near(b)))
            .unwrap();
        along(y1, y2, f64::from(s) / 2e4)
    };
    for (css, curve) in [
        ("linear", [0.0, 0.0, 1.0, 1.0]),
        ("ease", [0.25, 0.1, 0.25, 1.0]),
        ("ease-in", [0.42, 0.0, 1.0, 1.0]),
        ("ease-out", [0.0, 0.0, 0.58, 1.0]),
        ("ease-in-out", [0.42, 0.0, 0.58, 1.0]),
        ("cubic-bezier(0.3, 1.8, 0.6, -0.7)", [0.3, 1.8, 0.6, -0.7]),
    ] {
        let x = left(&format!("animation: a 1s {css}"));
        for t in [0, 50, 200, 500, 730, 990] {
            let (got, want) = (x(t.into()), bezier(curve, f64::from(t) / 1e3) * 100.0);
            assert!(
                (f64::from(got) - want).abs() < 0.06,
                "{css} at {t}: {got}, not {want}"
            );
        }
    }
    // Each kind of step at 0, a quarter, just before a half, a half and near 1.
    for (css, want) in [
        ("steps(4)", [0.0, 25.0, 25.0, 50.0, 75.0]),
        ("steps(4, end)", [0.0, 25.0, 25.0, 50.0, 75.0]),
        ("steps(4, jump-end)", [0.0, 25.0, 25.0, 50.0, 75.0]),
        ("steps(4, start)", [25.0, 50.0, 50.0, 75.0, 100.0]),
        ("steps(4, jump-start)", [25.0, 50.0, 50.0, 75.0, 100.0]),
        ("step-end", [0.0; 5]),
        ("step-start", [100.0; 5]),
    ] {
        let x = left(&format!("animation: a 1s {css}"));
        assert_eq!([0.0, 250.0, 499.0, 500.0, 999.0].map(x), want, "{css}");
    }
}

#[test]
fn turns_directions_and_fills_combine() {
    // Where a linear 1 s animation is while it runs, `None` where it isn't
    // applied, from css-animations' definitions.
    let expect = |t: f64, count: f64, alternate: bool, reverse: bool, before: bool, after: bool| {
        let local = t - 300.0;
        let turns = (local / 1000.0).clamp(0.0, count);
        let ended = local >= count * 1000.0;
        if (local < 0.0 && !before) || (ended && !after) {
            return 7.0;
        }
        // An ended animation is at the end of its last turn, not the start of
        // the next.
        let turn = if ended && turns.fract() == 0.0 {
            turns - 1.0
        } else {
            turns.floor()
        };
        let part = turns - turn;
        let back = reverse != (alternate && turn % 2.0 == 1.0);
        ((if back { 1.0 - part } else { part }) * 1e4).round() / 100.0
    };
    for count in [1.0, 2.0, 2.5, 3.0] {
        for (direction, alternate, reverse) in [
            ("normal", false, false),
            ("reverse", false, true),
            ("alternate", true, false),
            ("alternate-reverse", true, true),
        ] {
            for (fill, before, after) in [
                ("none", false, false),
                ("backwards", true, false),
                ("forwards", false, true),
                ("both", true, true),
            ] {
                let css = format!("animation: a 1s linear 300ms {count} {direction} {fill}");
                let x = left(&css);
                for t in [
                    0.0, 299.0, 300.0, 550.0, 1420.0, 2425.0, 2800.0, 3300.0, 9000.0,
                ] {
                    let want = expect(t, count, alternate, reverse, before, after);
                    let got = f64::from(x(t));
                    assert!((got - want).abs() < 0.02, "{css} at {t}: {got}, not {want}");
                }
            }
        }
    }
}

#[test]
fn an_overshooting_ease_leaves_values_legal() {
    let c = computed(
        ".this { animation: a 1s cubic-bezier(0.3, 4, 0.7, 4) }
         @keyframes a { 0% { opacity: 0; filter: blur(4px) } 100% { opacity: 0.9; filter: blur(0px) } }",
    );
    let style = c.at(500.0, 500.0);
    assert_eq!(style.opacity, 1.0);
    assert_eq!(style.filter, [crate::value::Filter::Blur(0.0)]);
}

#[test]
fn stacked_animations_keep_their_own_phase() {
    let spin = left("animation: a linear 800ms infinite");
    let sprite = left("animation: a linear 420ms infinite");
    // Any time is as cheap as the start: here most of a year in.
    let year = 3e10;
    for t in [0.0, 1.0, 419.0, 799.0] {
        let at = year + t;
        assert!((spin(at) - ((at % 800.0) / 8.0) as f32).abs() < 0.02);
        assert!((sprite(at) - ((at % 420.0) / 4.2) as f32).abs() < 0.02);
    }
}

#[test]
fn keyframes_fill_in_from_the_style() {
    let c = computed(
        ".this { opacity: 0.5; animation: a linear 1s } @keyframes a { 50% { opacity: 1; transform: rotate(90deg) } }",
    );
    assert_eq!(
        [
            c.at(250.0, 0.0).opacity,
            c.at(500.0, 0.0).opacity,
            c.at(750.0, 0.0).opacity
        ],
        [0.75, 1.0, 0.75]
    );
    assert_eq!(c.at(500.0, 0.0).transform, [Transform::RotateZ(90.0)]);
}

#[test]
fn a_lone_transform_turns_to_and_from_none() {
    let c = computed(
        ".this { animation: a linear 1s } @keyframes a { 50% { transform: rotate(90deg) scale(3) } }",
    );
    assert_eq!(
        c.at(250.0, 0.0).transform,
        [Transform::RotateZ(45.0), Transform::Scale(2.0, 2.0, 1.0)]
    );
}

#[test]
fn the_next_change_is_known() {
    let next = |css: &str, t: Ms| {
        computed(&format!(
            ".this {{ {css} }} @keyframes a {{ 0% {{ left: 0px }} 100% {{ left: 9px }} }}
             @keyframes rests {{ 0% {{ left: 0px }} 20%, 100% {{ left: 9px }} }}"
        ))
        .next_change(t)
        .map(|v| v.round())
    };
    assert_eq!(next("", 0.0), None);
    assert_eq!(next("animation: a 1s linear", 300.0), Some(300.0));
    assert_eq!(next("animation: a 1s linear", 1000.0), None);
    assert_eq!(next("animation: a 1s linear 5s", 300.0), Some(5000.0));
    assert_eq!(
        next("animation: a 1s steps(4) infinite", 1300.0),
        Some(1500.0)
    );
    assert_eq!(
        next("animation: a 1s steps(4) infinite reverse", 1300.0),
        Some(1500.0)
    );
    // Nothing moves between two keyframes that are the same.
    assert_eq!(
        next("animation: rests 1s linear infinite", 2500.0),
        Some(3000.0)
    );
}
