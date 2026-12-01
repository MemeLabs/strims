// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `exp` against std's `f64::exp`.

use strims_base::math::exp;

/// The distance between two non-negative finite f64s in units in the last
/// place: the gap between their bit patterns.
fn ulps(a: f64, b: f64) -> u64 {
    a.to_bits().abs_diff(b.to_bits())
}

fn worst(xs: impl Iterator<Item = f64>) -> (u64, f64) {
    let mut worst = (0, 0.0);
    for x in xs {
        let d = ulps(exp(x), x.exp());
        if d > worst.0 {
            worst = (d, x);
        }
    }
    worst
}

#[test]
fn exp_is_within_two_ulp_over_a_dense_grid() {
    let n = 1u64 << 22;
    let grid = (0..=n).map(|i| -745.0 * i as f64 / n as f64);
    let (d, x) = worst(grid);
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp_is_within_two_ulp_near_its_range_reduction_boundaries() {
    let ln2 = std::f64::consts::LN_2;
    let near = (-1076..=0).flat_map(|k| {
        let c = (f64::from(k) + 0.5) * ln2;
        (-64..=64i64).map(move |step| f64::from_bits(c.to_bits().wrapping_add_signed(step * 1024)))
    });
    let (d, x) = worst(near.filter(|x| (-745.0..=0.0).contains(x)));
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp_is_within_two_ulp_for_small_arguments() {
    let small =
        std::iter::successors(Some(-1e-300f64), |x| Some(x * 1.001)).take_while(|x| *x > -745.0);
    let (d, x) = worst(small);
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn exp_is_exact_at_zero() {
    assert_eq!(exp(0.0), 1.0);
    assert_eq!(exp(-0.0), 1.0);
}

#[test]
fn exp_is_zero_below_underflow() {
    for x in [-745.14, -746.0, -1000.0, -1e300, f64::NEG_INFINITY] {
        assert_eq!(exp(x).to_bits(), 0, "exp({x})");
    }
    assert_eq!(exp(-745.0), (-745.0f64).exp());
}

#[test]
fn exp_passes_nan_and_overflows_to_infinity() {
    assert!(exp(f64::NAN).is_nan());
    assert_eq!(exp(710.0), f64::INFINITY);
    assert_eq!(exp(f64::INFINITY), f64::INFINITY);
}
