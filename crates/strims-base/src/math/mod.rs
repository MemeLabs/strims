// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! log₂ x, e^x and 2^x from IEEE + − × ÷ and bit operations alone, never a
//! libm's, so every target computes the same bits.

mod exp;
mod log2;

pub use exp::{EXP_FLOPS, exp, exp2};
pub use log2::log2;
