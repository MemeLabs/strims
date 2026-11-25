// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Parity fixtures for other implementations of the runner (the looped
//! meter's trainer, hack/looped-meter/train, holds one in torch): nets of
//! pseudo-random weights and shapes, token sets for each, and what
//! [`Runner`] returns for them.
//!
//! ```text
//! cargo run -p strims-looped --example fixture -- <out.json>
//! ```
//!
//! writes, from a fixed seed (the same file every time):
//!
//! ```text
//! {"format": "strims-looped-fixture/1",
//!  "cases": [{"name": "...",
//!             "weights": "<the net's strims-looped/1 file, as text>",
//!             "runs": [{"n": 7, "numeric": [...], "categorical": [...],
//!                       "loops": 3, "flops": 12345,
//!                       "out": [...], "hidden": [...]}]}]}
//! ```
//!
//! `numeric`, `out` and `hidden` are f64s as the 16 hex digits of their
//! bits (`numeric` n × F and `hidden` n × d, row-major as [`Tokens`] and
//! [`Runner::hidden`] lay them out); `categorical` is n × C integers;
//! `loops` and `flops` are [`Run`]'s. The cases cover masks, per-head
//! scales, layers without heads or without a hidden layer, an empty block,
//! nets without numeric or categorical fields, loop rules that give R = 0,
//! and a net of the looped meter's shape (122 numeric fields, tables of
//! 3, 2 and 2 values, up to 45 tokens, raw fields up to 10⁶ beside their
//! lg twins).
//!
//! [`Run`]: strims_looped::Run

#![allow(clippy::print_stderr, clippy::indexing_slicing)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::fmt::Write as _;

use common::Gen;
use strims_looped::{
    Embedding, Head, Layer, Loops, Mask, Net, Readout, Runner, Tokens, default_scale,
};

/// One layer's shape: its heads' masks and scales (`None` the default),
/// d_k and d_hidden.
struct LayerShape {
    heads: Vec<(Mask, Option<f64>)>,
    d_k: usize,
    d_hidden: usize,
}

/// A net's shape and the token counts it runs over.
struct Case {
    name: String,
    d: usize,
    numeric: usize,
    tables: Vec<usize>,
    layers: Vec<LayerShape>,
    loops: Loops,
    out: usize,
    ns: Vec<usize>,
    /// Whether the tokens alternate raw values up to 10⁶ with their lg
    /// twins, as the meter's do.
    meter: bool,
}

fn layer(heads: &[(Mask, Option<f64>)], d_k: usize, d_hidden: usize) -> LayerShape {
    LayerShape {
        heads: heads.to_vec(),
        d_k,
        d_hidden,
    }
}

fn below(g: &mut Gen, n: usize) -> usize {
    let u = (g.next() + 1.0) / 2.0;
    ((u * n as f64) as usize).min(n.saturating_sub(1))
}

/// A case of random shape.
fn random_case(g: &mut Gen, i: usize) -> Case {
    let d = 1 + below(g, 12);
    let layers = (0..below(g, 4))
        .map(|_| {
            let heads = (0..below(g, 4))
                .map(|_| {
                    let mask = if below(g, 2) == 0 {
                        Mask::None
                    } else {
                        Mask::Causal
                    };
                    let scale = (below(g, 2) == 0).then(|| 0.05 + 1.95 * (g.next() + 1.0) / 2.0);
                    (mask, scale)
                })
                .collect::<Vec<_>>();
            layer(&heads, 1 + below(g, 5), below(g, 13))
        })
        .collect();
    let tables = (0..below(g, 4)).map(|_| 1 + below(g, 5)).collect();
    let loops = Loops {
        c: below(g, 4) as u32,
        lin: below(g, 3) as u32,
        div: 1 + below(g, 5) as u32,
        log2: below(g, 3) as u32,
    };
    let n_max = 2 + below(g, 14);
    Case {
        name: format!("random-{i}"),
        d,
        numeric: below(g, 7),
        tables,
        layers,
        loops,
        out: 1 + below(g, 3),
        ns: vec![1, 2, 1 + n_max / 2, n_max],
        meter: false,
    }
}

fn cases(g: &mut Gen) -> Vec<Case> {
    let none = (Mask::None, None);
    let causal = (Mask::Causal, None);
    let mut out = vec![
        Case {
            name: "one-head".to_owned(),
            d: 4,
            numeric: 1,
            tables: vec![],
            layers: vec![layer(&[none], 2, 3)],
            loops: Loops::fixed(1),
            out: 1,
            ns: vec![1, 3, 8],
            meter: false,
        },
        Case {
            name: "mixed".to_owned(),
            d: 8,
            numeric: 3,
            tables: vec![4, 2],
            layers: vec![
                layer(&[(Mask::None, Some(0.35)), causal], 4, 16),
                layer(&[], 1, 5),
            ],
            loops: Loops {
                c: 2,
                lin: 1,
                div: 3,
                log2: 1,
            },
            out: 2,
            ns: vec![1, 2, 5, 11],
            meter: false,
        },
        Case {
            name: "no-numeric".to_owned(),
            d: 6,
            numeric: 0,
            tables: vec![5],
            layers: vec![layer(&[causal, causal, (Mask::Causal, Some(1.7))], 1, 0)],
            loops: Loops {
                c: 0,
                lin: 0,
                div: 1,
                log2: 2,
            },
            out: 3,
            ns: vec![1, 2, 6],
            meter: false,
        },
        Case {
            name: "empty-block".to_owned(),
            d: 5,
            numeric: 2,
            tables: vec![3],
            layers: vec![],
            loops: Loops::fixed(3),
            out: 1,
            ns: vec![1, 4],
            meter: false,
        },
        Case {
            name: "meter-shaped".to_owned(),
            d: 16,
            numeric: 122,
            tables: vec![3, 2, 2],
            layers: vec![
                layer(&[none, causal], 8, 32),
                layer(&[(Mask::Causal, Some(0.6)), none], 8, 32),
            ],
            loops: Loops {
                c: 1,
                lin: 1,
                div: 16,
                log2: 1,
            },
            out: 2,
            ns: vec![1, 7, 23, 45],
            meter: true,
        },
    ];
    out.extend((0..6).map(|i| random_case(g, i)));
    out
}

/// The case's net: weights scaled as the crate's tests scale theirs, the
/// meter's raw fields' embedding rows by the inverse of their magnitude.
fn net(g: &mut Gen, c: &Case) -> Net {
    let d = c.d;
    let mut numeric = g.matrix(c.numeric, d, 0.5);
    if c.meter {
        for (f, row) in numeric.data.chunks_exact_mut(d).enumerate() {
            if f % 2 == 0 {
                row.iter_mut().for_each(|w| *w *= 1e-6);
            } else {
                row.iter_mut().for_each(|w| *w *= 0.05);
            }
        }
    }
    let embedding = Embedding {
        bias: g.vector(d, 0.5),
        numeric,
        tables: c.tables.iter().map(|&v| g.matrix(v, d, 0.5)).collect(),
    };
    let w = 1.0 / d as f64;
    // The meter's shape at its most passes stays well conditioned: q, k
    // and v of 1/√d, as a trained net's start, keep its scores small enough
    // that rounding doesn't grow past the parity test's tolerance.
    let qkv = if c.meter {
        1.0 / (d as f64).sqrt()
    } else {
        1.0
    };
    let layers = c
        .layers
        .iter()
        .map(|l| Layer {
            d_k: l.d_k,
            heads: l
                .heads
                .iter()
                .map(|&(mask, scale)| Head {
                    q: g.matrix(d, l.d_k, qkv),
                    k: g.matrix(d, l.d_k, qkv),
                    v: g.matrix(d, l.d_k, qkv),
                    scale: scale.unwrap_or_else(|| default_scale(l.d_k)),
                    mask,
                })
                .collect(),
            o: g.matrix(l.heads.len() * l.d_k, d, w),
            w1: g.matrix(l.d_hidden, d, w),
            b1: g.vector(l.d_hidden, 0.1),
            w2: g.matrix(d, l.d_hidden, w),
            b2: g.vector(d, 0.1),
        })
        .collect();
    let readout = Readout {
        w: g.matrix(c.out, d, 1.0),
        b: g.vector(c.out, 1.0),
    };
    Net::new(d, embedding, layers, c.loops, readout).unwrap_or_else(|e| {
        eprintln!("{}: {e}", c.name);
        std::process::exit(1);
    })
}

/// n tokens of the case's fields: values in [−4, 4), or for the meter's
/// shape raw values up to 10⁶ in even fields and their lg twins in odd.
fn tokens(g: &mut Gen, c: &Case, n: usize) -> (Vec<f64>, Vec<u32>) {
    let mut x = Vec::with_capacity(n * c.numeric);
    for _ in 0..n {
        let mut raw = 0.0;
        for f in 0..c.numeric {
            let v = if !c.meter {
                g.next() * 4.0
            } else if f % 2 == 0 {
                raw = g.next() * 10f64.powi(below(g, 7) as i32);
                raw
            } else if raw < 0.0 {
                -strims_looped::log2(1.0 - raw)
            } else {
                strims_looped::log2(1.0 + raw)
            };
            x.push(v);
        }
    }
    let mut cat = Vec::with_capacity(n * c.tables.len());
    for _ in 0..n {
        for &v in &c.tables {
            cat.push(below(g, v) as u32);
        }
    }
    (x, cat)
}

fn hex(s: &mut String, v: &[f64]) {
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "\"{:016x}\"", x.to_bits());
    }
    s.push(']');
}

fn string(s: &mut String, text: &str) {
    s.push('"');
    for ch in text.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            ch if u32::from(ch) < 0x20 => {
                let _ = write!(s, "\\u{:04x}", u32::from(ch));
            }
            ch => s.push(ch),
        }
    }
    s.push('"');
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: fixture <out.json>");
        std::process::exit(2);
    };
    let mut g = Gen(0x5eed_100b);
    let mut runner = Runner::new();
    let mut s = String::from("{\"format\": \"strims-looped-fixture/1\", \"cases\": [\n");
    for (ci, c) in cases(&mut g).iter().enumerate() {
        let net = net(&mut g, c);
        if ci > 0 {
            s.push_str(",\n");
        }
        s.push_str("{\"name\": ");
        string(&mut s, &c.name);
        s.push_str(", \"weights\": ");
        string(&mut s, &net.to_json());
        s.push_str(", \"runs\": [");
        for (ri, &n) in c.ns.iter().enumerate() {
            let (x, cat) = tokens(&mut g, c, n);
            let tokens = Tokens {
                n,
                numeric: &x,
                categorical: &cat,
            };
            let (out, loops, flops) = match runner.run(&net, tokens) {
                Ok(run) => (run.out.to_vec(), run.loops, run.flops),
                Err(e) => {
                    eprintln!("{} over {n} tokens: {e}", c.name);
                    std::process::exit(1);
                }
            };
            if ri > 0 {
                s.push(',');
            }
            let _ = write!(s, "\n {{\"n\": {n}, \"numeric\": ");
            hex(&mut s, &x);
            s.push_str(", \"categorical\": [");
            for (i, v) in cat.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{v}");
            }
            let _ = write!(s, "], \"loops\": {loops}, \"flops\": {flops}, \"out\": ");
            hex(&mut s, &out);
            s.push_str(", \"hidden\": ");
            hex(&mut s, runner.hidden());
            s.push('}');
        }
        s.push_str("]}");
    }
    s.push_str("\n]}\n");
    if let Err(e) = std::fs::write(&path, s) {
        eprintln!("{path}: {e}");
        std::process::exit(1);
    }
}
