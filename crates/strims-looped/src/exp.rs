// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! e^x and 2^x from IEEE + − × and bit operations alone, so every target
//! computes the same bits.
//!
//! x = k·ln2 + r with k = round(x / ln2) and |r| ≤ ln2/2, so
//! e^x = 2^k · e^r. ln2 is split Cody–Waite style into `LN2_HI`, whose 21
//! low mantissa bits are zero so k·`LN2_HI` is exact for every k reached,
//! and `LN2_LO`, the rest. e^r is 1 + r + r²·q(r), q the degree-13 Taylor
//! series' tail (truncation below 0.05 ulp on |r| ≤ ln2/2), evaluated by
//! Horner. 2^k is built from its exponent bits, in two steps outside the
//! normal exponents: below k = −1022 an exact one by 2^(k+64) and one
//! rounding by 2^-64, at k = 1024 one by 2^1023 and one by 2.
//!
//! 2^x reduces exactly: k = round(x), r = x − k with |r| ≤ ½, and
//! 2^r = e^(r·ln2) by the same polynomial, r·ln2 rounded once (|r·ln2| ≤
//! ln2/2, its error under a quarter ulp of the result).

/// The f64 operations of one [`exp`]: two range comparisons, 1 multiply and
/// 2 adds to round x/ln2, 4 to reduce, 1 to square r, 11 multiply-adds (22)
/// for q, 3 to assemble e^r and 2 to scale it.
pub const EXP_FLOPS: u64 = 37;

/// Below this e^x rounds to 0: e^x < 2^-1075, half the least subnormal.
const MIN_ARG: f64 = -7.451_332_191_019_411e2;
/// Above this e^x overflows to infinity.
const MAX_ARG: f64 = 7.097_827_128_933_84e2;

const LN2_HI: f64 = f64::from_bits(0x3fe6_2e42_fee0_0000);
const LN2_LO: f64 = f64::from_bits(0x3dea_39ef_3579_3c76);
const INV_LN2: f64 = f64::from_bits(0x3ff7_1547_652b_82fe);
const LN2: f64 = f64::from_bits(0x3fe6_2e42_fefa_39ef);
/// 1.5·2^52: adding and subtracting it rounds |t| < 2^51 to the nearest
/// integer (ties to even).
const ROUND: f64 = 6_755_399_441_055_744.0;

const C2: f64 = 1.0 / 2.0;
const C3: f64 = 1.0 / 6.0;
const C4: f64 = 1.0 / 24.0;
const C5: f64 = 1.0 / 120.0;
const C6: f64 = 1.0 / 720.0;
const C7: f64 = 1.0 / 5_040.0;
const C8: f64 = 1.0 / 40_320.0;
const C9: f64 = 1.0 / 362_880.0;
const C10: f64 = 1.0 / 3_628_800.0;
const C11: f64 = 1.0 / 39_916_800.0;
const C12: f64 = 1.0 / 479_001_600.0;
const C13: f64 = 1.0 / 6_227_020_800.0;

/// e^x, within 2 ulp of std's `f64::exp` over [−745, 0], exactly 1 at 0
/// and 0 below the underflow point (x < −745.1332…); +∞ above 709.78 and
/// NaN for NaN.
///
/// Built from + − × and bit operations only, never an FMA, so the result is
/// the same on every target. Every argument takes the same operations (an
/// out-of-range one is computed at 0 and its result replaced), so the
/// cost doesn't depend on the data and a loop of calls can vectorise.
pub fn exp(x: f64) -> f64 {
    let below = x < MIN_ARG;
    let above = x > MAX_ARG;
    let x = if below || above { 0.0 } else { x };
    let t = x * INV_LN2;
    let shifted = t + ROUND;
    let kd = shifted - ROUND;
    // `shifted` has the exponent of ROUND and an ulp of 1, so its bits
    // differ from ROUND's by k. NaN gives an arbitrary k and a NaN result.
    let k = (shifted.to_bits() as i64).wrapping_sub(ROUND.to_bits() as i64);
    let hi = x - kd * LN2_HI;
    let lo = kd * LN2_LO;
    let r = hi - lo;
    let y = scale(exp_reduced(r), k);
    if below {
        0.0
    } else if above {
        f64::INFINITY
    } else {
        y
    }
}

/// Below this 2^x rounds to 0: 2^-1075, half the least subnormal, is a
/// tie that rounds to even.
const MIN_ARG2: f64 = -1075.0;
/// From this on 2^x overflows to infinity.
const MAX_ARG2: f64 = 1024.0;

/// 2^x, within 2 ulp of std's `f64::exp2` over [−1075, 1024), exactly 2^k
/// at every integer k in [−1074, 1023], 0 at and below −1075 (just above
/// it 2^-1074, as std), +∞ from 1024 on and NaN for NaN.
///
/// Built as [`exp`] is: + − × and bit operations only, never an FMA, and
/// the same operations for every argument.
pub fn exp2(x: f64) -> f64 {
    let below = x < MIN_ARG2;
    let above = x >= MAX_ARG2;
    let x = if below || above { 0.0 } else { x };
    let shifted = x + ROUND;
    let kd = shifted - ROUND;
    let k = (shifted.to_bits() as i64).wrapping_sub(ROUND.to_bits() as i64);
    // Exact: |x| < 2^11 and kd is x rounded to an integer.
    let r = x - kd;
    let y = scale(exp_reduced(r * LN2), k);
    if below {
        0.0
    } else if above {
        f64::INFINITY
    } else {
        y
    }
}

/// e^r for |r| ≤ ln2/2: 1 + r + r²·q(r), q by Horner from its highest
/// coefficient.
fn exp_reduced(r: f64) -> f64 {
    let r2 = r * r;
    let mut q = C13;
    q = q * r + C12;
    q = q * r + C11;
    q = q * r + C10;
    q = q * r + C9;
    q = q * r + C8;
    q = q * r + C7;
    q = q * r + C6;
    q = q * r + C5;
    q = q * r + C4;
    q = q * r + C3;
    q = q * r + C2;
    1.0 + (r + r2 * q)
}

/// p·2^k for p in [½, 2) and k in [−1075, 1024], with at most one rounding.
/// The first product, p·2^k', is exact for k' in [−1021, 1023], and at
/// k' = −1022 unless p < 1 (x in about [−708.74, −708.40]): that subnormal
/// product is then the one rounding, the second factor being 1. Otherwise
/// only the second factor (1, 2 or 2^−64) can round, and only a subnormal
/// or overflowing result.
fn scale(p: f64, k: i64) -> f64 {
    let (k, second) = if k < -1022 {
        (k.wrapping_add(64), TWO_M64)
    } else if k > 1023 {
        (k.wrapping_sub(1), 2.0)
    } else {
        (k, 1.0)
    };
    let biased = k.wrapping_add(1023) as u64;
    p * f64::from_bits(biased << 52) * second
}

const TWO_M64: f64 = f64::from_bits((1023 - 64) << 52);
