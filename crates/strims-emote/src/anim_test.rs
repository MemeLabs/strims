// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::css::{Element, Part, Sheet};
use crate::style::compute;
use crate::value::{Len, Transform};

fn computed(css: &str) -> Computed {
    let class = "m".into();
    let sheet = Sheet::scoped(css, &class, &Default::default()).unwrap();
    compute(
        &[&sheet],
        &[Element {
            classes: vec![class],
            hover: false,
        }],
        Part::Element,
        None,
        &[],
    )
}

fn left(css: &str) -> impl Fn(Ms) -> f32 {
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
