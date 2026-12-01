// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A looped transformer runner: tokens go through an embedding, R passes of
//! one shared block of layers, and a linear readout of the query token.
//! The crate holds no task: a net is its weights, written by hand as
//! formulas and loaded from a weights file ([`Net::from_json`]), and the
//! same runner evaluates any of them.
//!
//! # The model
//!
//! A run takes n ≥ 1 tokens ([`Tokens`]); token 0 is the query. Each token
//! carries F numeric fields (f64) and C categorical fields (u32), F and C
//! fixed by the net's embedding.
//!
//! - **Embedding.** h0_t = bias + Σ_f x_{t,f}·E_f + Σ_c T_c[v_{t,c}], with
//!   one d-row E_f per numeric field and one table T_c of d-rows per
//!   categorical field. A value outside its table is an error
//!   ([`Error::Categorical`]), checked before any work.
//! - **Block.** The layers in order, the whole block applied R times with
//!   the same weights. Each layer is
//!   h ← h + concat_heads(softmax(Q·Kᵀ·scale + mask)·V)·W_O, then
//!   h ← h + (W2·ReLU(W1·h + b1) + b2), with Q, K, V = h·W_q, h·W_k, h·W_v
//!   per head (each d × d_k), W_O of (heads·d_k) × d over the heads'
//!   outputs concatenated in order, W1 of d_hidden × d and W2 of
//!   d × d_hidden. Every head reads the h the layer started from. A
//!   head's mask is none or causal (token i attends to j ≤ i). A layer
//!   without heads has no attention step. Nothing is normalised.
//! - **Loops.** R = c + lin·⌈n/div⌉ + log2·⌈log₂ n⌉ ([`Loops`]), with
//!   ⌈log₂ 1⌉ = 0.
//! - **Readout.** out = W_r·h_final\[0\] + b_r, W_r of out × d.
//!
//! # Numerics
//!
//! Everything is f64 and a run uses only IEEE + − × ÷, comparisons and bit
//! operations, each correctly rounded on every target, in a fixed order:
//! so a run's output is bit-identical natively and in wasm32 (a head's
//! default scale, [`default_scale`], takes IEEE's square root, as
//! correctly rounded, once when the head is built). Rust never
//! contracts a·b + c into an FMA, and the crate calls no `mul_add` and no
//! libm; softmax's exponential is [`exp`]. [`log2`] and [`exp2`] are built
//! the same way, for callers that take a net's inputs and outputs in log₂
//! (all three are [`strims_base::math`]'s). The orders:
//!
//! - every matrix product's output is a sum from 0.0 over its inputs in
//!   index order, each term rounded before it is added;
//! - biases are added after the sum (b1, b2, b_r), except the embedding's,
//!   which comes first; then the numeric terms, then the categorical ones,
//!   each in field order;
//! - the feed-forward adds W2·u + b2 to h as one value;
//! - softmax: each score is (q·k)·scale; the row's max m starts at −∞; each
//!   weight is e^(s − m); the weighted values and the weights' sum are sums
//!   from 0.0 over the keys in order, and each output is a weighted value
//!   divided by the sum;
//! - ReLU(a) is a if a > 0, else +0.0 (NaN too).
//!
//! The readout canonicalises NaN to `f64::NAN`, so even an overflowing net
//! reads the same bits everywhere.
//!
//! # Cost
//!
//! A run counts FLOPs ([`Run::flops`]) and [`Net::flops`] gives the same
//! count for n tokens without running, so a caller can cap a net's cost
//! before it runs. The rule: every f64 +, −, ×, ÷ and comparison is one
//! FLOP (a multiply-add is two), each [`exp`] is [`EXP_FLOPS`], copies and
//! integer work are free. Per pass, a layer over n tokens costs, per head,
//! n·6·d·d_k for Q, K and V, (4·d_k + 4 + EXP_FLOPS) per attended pair
//! (n² of them, or n(n+1)/2 causal) and n·d_k for the divisions; then
//! n·(2·heads·d_k·d + d) for W_O and the residual, and
//! n·(d_hidden·(2d + 2) + d·(2·d_hidden + 2)) for the feed-forward. The
//! embedding costs n·(2d·F + d·C), the readout out·(2d + 1). [`exp`] takes
//! the same operations for every argument, so a run's time follows its
//! count, whatever its weights and tokens (subnormal arithmetic, where
//! hardware is slow at it, aside). Time per run
//! is O(R · layers · (heads·n²·d_k + n·d·d_hidden)); a [`Runner`] reuses
//! its buffers, so runs no larger than an earlier one don't allocate.
//!
//! # The weights file
//!
//! JSON, one object. Integers are plain digits; weights are JSON numbers
//! (an integer literal reads as that f64), finite (no `NaN` or `Infinity`).
//! Every tensor is `{"shape": [...], "data": [...]}`, `data` flat and
//! row-major, and its shape must equal the one its dimensions imply. Every
//! key below is required unless marked optional, and any other key is
//! refused.
//!
//! ```text
//! {
//!   "format": "strims-looped/1",
//!   "d": 32,                     // residual width
//!   "numeric": 3,                // F, numeric fields per token
//!   "categorical": [4, 2],       // values per categorical field (C = 2)
//!   "out": 1,                    // readout length
//!   "loops": {"c": 2, "lin": 1, "div": 64, "log2": 1},   // div ≥ 1
//!   "embedding": {
//!     "bias": [d], "numeric": [F, d],
//!     "tables": [[4, d], [2, d]]  // one per categorical field
//!   },
//!   "layers": [{
//!     "d_k": 8, "d_hidden": 64,
//!     "heads": [{
//!       "q": [d, d_k], "k": [d, d_k], "v": [d, d_k],
//!       "scale": 0.35,           // optional, default 1/√d_k
//!       "mask": "none"           // optional, "none" (default) or "causal"
//!     }],
//!     "o": [heads·d_k, d],
//!     "w1": [d_hidden, d], "b1": [d_hidden],
//!     "w2": [d, d_hidden], "b2": [d]
//!   }],
//!   "readout": {"w": [out, d], "b": [out]},
//!   "meta": {"schema": "..."}    // optional, any value
//! }
//! ```
//!
//! (`[r, c]` stands for a tensor of that shape.) No run reads `meta`: where
//! it is an object, its top-level string values are the net's notes
//! ([`Net::meta`]), which a caller may check (the schema of the tokens a
//! net was written for, say), and the rest of it is ignored. Loading
//! reports the weight count, every stored f64 including each head's scale
//! ([`Net::weight_count`]). A Python writer needs only the standard
//! library; `json` writes each float as its shortest round-trip text:
//!
//! ```text
//! import json
//! def tensor(shape, data):
//!     return {"shape": list(shape), "data": [float(x) for x in data]}
//! net = {"format": "strims-looped/1", "d": d, ...}
//! with open("meter.json", "w") as f:
//!     json.dump(net, f, allow_nan=False)
//! ```

mod error;
mod json;
mod net;
mod run;

pub use error::Error;
pub use json::FORMAT;
pub use net::{Embedding, Head, Layer, Loops, Mask, Matrix, Net, Readout, default_scale};
pub use run::{Run, Runner, Tokens};
pub use strims_base::math::{EXP_FLOPS, exp, exp2, log2};
