// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `exp2` against std's `f64::exp2`.

use strims_base::math::exp2;

/// The distance between two non-negative finite f64s in units in the last
/// place: the gap between their bit patterns.
fn ulps(a: f64, b: f64) -> u64 {
    a.to_bits().abs_diff(b.to_bits())
}

fn worst(xs: impl Iterator<Item = f64>) -> (u64, f64) {
    let mut worst = (0, 0.0);
    for x in xs {
        let d = ulps(exp2(x), x.exp2());
        if d > worst.0 {
            worst = (d, x);
        }
    }
    worst
}

#[test]
fn exp2_is_within_two_ulp_over_a_dense_grid() {
    let n = 1u64 << 22;
    let grid = (0..n).map(|i| -1075.0 + 2099.0 * i as f64 / n as f64);
    let (d, x) = worst(grid);
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp2_is_within_two_ulp_near_its_range_reduction_boundaries() {
    let near = (-1075..=1023).flat_map(|k| {
        let c = f64::from(k) + 0.5;
        (-64..=64i64).map(move |step| f64::from_bits(c.to_bits().wrapping_add_signed(step * 1024)))
    });
    let (d, x) = worst(near.filter(|x| (-1075.0..1024.0).contains(x)));
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp2_is_within_two_ulp_for_small_arguments() {
    let small = std::iter::successors(Some(1e-300f64), |x| Some(x * 1.001))
        .take_while(|x| *x < 1.0)
        .flat_map(|x| [x, -x]);
    let (d, x) = worst(small);
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp2_is_exact_at_integers() {
    for k in -1074..=1023 {
        let x = f64::from(k);
        assert_eq!(exp2(x).to_bits(), x.exp2().to_bits(), "exp2({k})");
    }
    assert_eq!(exp2(0.0), 1.0);
    assert_eq!(exp2(-0.0), 1.0);
}

#[test]
fn exp2_is_zero_below_underflow_and_infinite_from_overflow() {
    for x in [-1075.0, -1076.0, -1e300, f64::NEG_INFINITY] {
        assert_eq!(exp2(x).to_bits(), 0, "exp2({x})");
    }
    assert_eq!(exp2(-1074.9).to_bits(), 1);
    for x in [1024.0, 1e300, f64::INFINITY] {
        assert_eq!(exp2(x), f64::INFINITY, "exp2({x})");
    }
    assert!(exp2(1023.999).is_finite());
    assert!(exp2(f64::NAN).is_nan());
}
