// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `log2` against std's `f64::log2`.

use strims_base::math::log2;

/// The distance between two finite f64s of the same sign in units in the
/// last place: the gap between their bit patterns.
fn ulps(a: f64, b: f64) -> u64 {
    if a == b {
        0
    } else {
        a.to_bits().abs_diff(b.to_bits())
    }
}

fn worst(xs: impl Iterator<Item = f64>) -> (u64, f64) {
    let mut worst = (0, 0.0);
    for x in xs {
        let d = ulps(log2(x), x.log2());
        if d > worst.0 {
            worst = (d, x);
        }
    }
    worst
}

#[test]
fn log2_is_within_two_ulp_over_every_binade() {
    // Every binade from the subnormals to the largest, 2^12 mantissas each.
    let grid = (0..(1u64 << 11)).flat_map(|e| {
        (0..(1u64 << 12)).map(move |i| {
            let low = i.wrapping_mul(0x9e37_79b9) & ((1 << 40) - 1);
            f64::from_bits((e << 52) | (i << 40) | low)
        })
    });
    let (d, x) = worst(grid.filter(|x| *x > 0.0 && x.is_finite()));
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn log2_is_within_two_ulp_near_one() {
    let n = 1u64 << 21;
    let grid = (0..=n).map(|i| 0.5 + 1.5 * i as f64 / n as f64);
    let (d, x) = worst(grid);
    assert!(d <= 2, "{d} ulp at {x}");
    let close = (-(1i64 << 16)..=(1i64 << 16))
        .map(|step| f64::from_bits(1f64.to_bits().wrapping_add_signed(step * 7)));
    let (d, x) = worst(close);
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn log2_is_within_two_ulp_near_its_reduction_boundary() {
    let sqrt2 = std::f64::consts::SQRT_2;
    let near = (-1074..=1023).flat_map(|k| {
        let c = sqrt2 * f64::from(k).exp2();
        (-64..=64i64).map(move |step| f64::from_bits(c.to_bits().wrapping_add_signed(step)))
    });
    let (d, x) = worst(near.filter(|x| *x > 0.0 && x.is_finite()));
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn log2_is_within_two_ulp_of_one_plus_magnitudes() {
    // lg(v) = log2(1 + v) over the magnitudes a meter's inputs carry.
    let vs = std::iter::successors(Some(1e-9f64), |v| Some(v * 1.0001)).take_while(|v| *v < 1e15);
    let (d, x) = worst(vs.map(|v| 1.0 + v));
    assert!(d <= 2, "{d} ulp at {x}");
}

#[test]
fn log2_is_exact_at_powers_of_two() {
    for k in -1074..=1023 {
        let x = f64::from(k).exp2();
        assert_eq!(log2(x), f64::from(k), "log2(2^{k})");
    }
}

#[test]
fn log2_handles_zero_infinity_negatives_and_nan() {
    assert_eq!(log2(0.0), f64::NEG_INFINITY);
    assert_eq!(log2(-0.0), f64::NEG_INFINITY);
    assert_eq!(log2(f64::INFINITY), f64::INFINITY);
    assert!(log2(-1.0).is_nan());
    assert!(log2(f64::NEG_INFINITY).is_nan());
    assert!(log2(f64::NAN).is_nan());
}

/// A fold of the bits `f` gives over a grid of arguments.
fn digest(f: impl Fn(f64) -> f64, xs: impl Iterator<Item = f64>) -> u64 {
    xs.fold(0u64, |h, x| {
        (h.rotate_left(5) ^ f(x).to_bits()).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    })
}

#[test]
fn log2_and_exp2_give_pinned_bits() {
    let grid = || (1..=1 << 16).map(|i| f64::from(i) * 0.013_7);
    let log2_bits = digest(log2, grid());
    let exp2_bits = digest(strims_base::math::exp2, grid().map(|x| x - 450.0));
    assert_eq!(
        (log2_bits, exp2_bits),
        (12_073_270_031_933_155_584, 11_645_318_295_692_603_408)
    );
}
