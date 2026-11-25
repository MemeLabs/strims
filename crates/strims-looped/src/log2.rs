// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! log₂ x from IEEE + − × ÷ and bit operations alone, so every target
//! computes the same bits.
//!
//! x = 2^e · m with m in (√2/2, √2] from the exponent bits (a subnormal
//! scaled by 2^54 first), so log₂ x = e + log(1 + f)/ln2 with f = m − 1,
//! exact. With s = f/(2 + f), log(1 + f) = 2·atanh(s) =
//! f − (f²/2 − s·(f²/2 + R)), R = Σ_{k≥1} 2s^(2k)/(2k + 1) the Taylor
//! series of 2·atanh(s)/s − 2 to s²⁰ (|s| ≤ 0.1716, truncation below
//! 0.01 ulp), so s's rounding reaches only the small correction. The
//! leading f − f²/2 is split into a head of 21 significant bits and the
//! rest, and 1/ln2 into `INV_LN2_HI` (32 significant bits) and
//! `INV_LN2_LO`, so the head's product is exact; e is added to the head
//! before the tail, its rounding error carried into the tail.

/// 1/ln2's leading 32 significant bits ...
const INV_LN2_HI: f64 = f64::from_bits(0x3ff7_1547_6520_0000);
/// ... and the rest.
const INV_LN2_LO: f64 = f64::from_bits(0x3de7_05fc_2eef_a200);
const SQRT2: f64 = f64::from_bits(0x3ff6_a09e_667f_3bcd);
const TWO_54: f64 = f64::from_bits((1023 + 54) << 52);
const MANTISSA: u64 = (1 << 52) - 1;
const ONE: u64 = 1023 << 52;
/// Keeps an f64's sign, exponent and 20 leading mantissa bits.
const HEAD: u64 = 0xffff_ffff_0000_0000;

const R1: f64 = 2.0 / 3.0;
const R2: f64 = 2.0 / 5.0;
const R3: f64 = 2.0 / 7.0;
const R4: f64 = 2.0 / 9.0;
const R5: f64 = 2.0 / 11.0;
const R6: f64 = 2.0 / 13.0;
const R7: f64 = 2.0 / 15.0;
const R8: f64 = 2.0 / 17.0;
const R9: f64 = 2.0 / 19.0;
const R10: f64 = 2.0 / 21.0;

/// log₂ x, within 2 ulp of std's `f64::log2` for every positive x,
/// exactly k at x = 2^k; −∞ at ±0, +∞ at +∞, NaN below 0 and for NaN.
///
/// Built from + − × ÷ and bit operations only, never an FMA, so the result
/// is the same on every target.
pub fn log2(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x == f64::INFINITY {
        return f64::INFINITY;
    }
    let (x, bias) = if x < f64::MIN_POSITIVE {
        (x * TWO_54, -54)
    } else {
        (x, 0)
    };
    let bits = x.to_bits();
    let mut e = ((bits >> 52) as i64) - 1023 + bias;
    let mut m = f64::from_bits((bits & MANTISSA) | ONE);
    if m > SQRT2 {
        m *= 0.5;
        e += 1;
    }
    // Exact: m is in [½, 2].
    let f = m - 1.0;
    let s = f / (2.0 + f);
    let z = s * s;
    let mut r = R10;
    r = r * z + R9;
    r = r * z + R8;
    r = r * z + R7;
    r = r * z + R6;
    r = r * z + R5;
    r = r * z + R4;
    r = r * z + R3;
    r = r * z + R2;
    r = r * z + R1;
    r *= z;
    let hfsq = 0.5 * f * f;
    let correction = s * (hfsq + r);
    let hi = f64::from_bits((f - hfsq).to_bits() & HEAD);
    let lo = (f - hi) - hfsq + correction;
    let head = hi * INV_LN2_HI;
    let tail = (lo + hi) * INV_LN2_LO + lo * INV_LN2_HI;
    let y = e as f64;
    let w = y + head;
    let tail = tail + ((y - w) + head);
    tail + w
}
