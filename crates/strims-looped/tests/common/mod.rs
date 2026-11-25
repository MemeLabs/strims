// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Nets of pseudo-random weights for the tests.

#![allow(clippy::unwrap_used, dead_code)]

use strims_looped::{Embedding, Head, Layer, Loops, Mask, Matrix, Net, Readout};

/// splitmix64, mapped to [−1, 1).
pub struct Gen(pub u64);

impl Gen {
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }

    pub fn matrix(&mut self, rows: usize, cols: usize, scale: f64) -> Matrix {
        Matrix::from_fn(rows, cols, |_, _| self.next() * scale)
    }

    pub fn vector(&mut self, len: usize, scale: f64) -> Vec<f64> {
        (0..len).map(|_| self.next() * scale).collect()
    }
}

/// A net of `layers` layers of random weights: each layer `heads` heads of
/// `d_k`, alternating masks, the given loop rule.
pub fn random_net(
    g: &mut Gen,
    d: usize,
    numeric: usize,
    tables: &[usize],
    layers: &[(usize, usize, usize)],
    loops: Loops,
    out: usize,
) -> Net {
    let embedding = Embedding {
        bias: g.vector(d, 0.5),
        numeric: g.matrix(numeric, d, 0.5),
        tables: tables.iter().map(|&v| g.matrix(v, d, 0.5)).collect(),
    };
    let layers = layers
        .iter()
        .enumerate()
        .map(|(l, &(heads, d_k, d_hidden))| {
            let w = 1.0 / (d as f64);
            Layer {
                d_k,
                heads: (0..heads)
                    .map(|h| {
                        let mask = if (l + h) % 2 == 0 {
                            Mask::None
                        } else {
                            Mask::Causal
                        };
                        Head::new(
                            g.matrix(d, d_k, 1.0),
                            g.matrix(d, d_k, 1.0),
                            g.matrix(d, d_k, 1.0),
                            mask,
                        )
                    })
                    .collect(),
                o: g.matrix(heads * d_k, d, w),
                w1: g.matrix(d_hidden, d, w),
                b1: g.vector(d_hidden, 0.1),
                w2: g.matrix(d, d_hidden, w),
                b2: g.vector(d, 0.1),
            }
        })
        .collect();
    let readout = Readout {
        w: g.matrix(out, d, 1.0),
        b: g.vector(out, 1.0),
    };
    Net::new(d, embedding, layers, loops, readout).unwrap()
}

/// n tokens of random numeric fields and categorical values in range.
pub fn random_tokens(
    g: &mut Gen,
    n: usize,
    numeric: usize,
    tables: &[usize],
) -> (Vec<f64>, Vec<u32>) {
    let x = (0..n * numeric).map(|_| g.next() * 4.0).collect();
    let mut c = Vec::with_capacity(n * tables.len());
    for _ in 0..n {
        for &v in tables {
            let u = (g.next() + 1.0) / 2.0;
            c.push(((u * v as f64) as u32).min(v as u32 - 1));
        }
    }
    (x, c)
}
