// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The runner: embedding, R passes of the block, readout.

use strims_base::math::exp;

use crate::net::{
    Mask, Matrix, embed_flops, ffn_flops, out_flops, qkv_flops, query_flops, readout_flops,
};
use crate::{Error, Layer, Net};

/// A run's input: n tokens, token 0 the query. Token t's numeric fields are
/// `numeric[t·F .. (t+1)·F]` and its categorical ones
/// `categorical[t·C .. (t+1)·C]`, F and C the net's field counts.
#[derive(Debug, Clone, Copy)]
pub struct Tokens<'a> {
    pub n: usize,
    pub numeric: &'a [f64],
    pub categorical: &'a [u32],
}

/// What a run returned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run<'a> {
    /// The readout, NaN canonicalised to `f64::NAN`.
    pub out: &'a [f64],
    /// R, the block's passes.
    pub loops: u64,
    /// The FLOPs spent, by the crate's counting rule; equal to
    /// [`Net::flops`] for the same n.
    pub flops: u64,
}

/// Runs nets over token sequences. It keeps its buffers between runs, so a
/// run allocates only when it needs more room than every earlier one did.
#[derive(Debug, Default)]
pub struct Runner {
    /// n × d, the residual stream.
    h: Vec<f64>,
    /// n × d_k, one head's queries.
    q: Vec<f64>,
    /// d_k × n, one head's keys, transposed.
    kt: Vec<f64>,
    /// n × d_k, one head's values.
    v: Vec<f64>,
    /// n × (heads·d_k), the heads' outputs.
    cat: Vec<f64>,
    /// n, one query's scores, then their exponentials.
    scores: Vec<f64>,
    /// d_k: one key, or one query's weighted values.
    acc: Vec<f64>,
    /// d_hidden.
    u: Vec<f64>,
    /// d.
    f: Vec<f64>,
    out: Vec<f64>,
}

impl Runner {
    /// A runner without buffers; its first run allocates them.
    pub fn new() -> Self {
        Self::default()
    }

    /// The residual stream after the last run's final pass, n × d row-major
    /// (empty before the first run). NaN payloads in it may differ between
    /// targets; [`Run::out`] canonicalises them.
    pub fn hidden(&self) -> &[f64] {
        &self.h
    }

    /// Runs `net` over `tokens`. Before any work, refuses an empty sequence,
    /// field slices of the wrong length, out-of-range categorical values and
    /// a sequence too long for its buffers to be allocated.
    pub fn run(&mut self, net: &Net, tokens: Tokens<'_>) -> Result<Run<'_>, Error> {
        let n = tokens.n;
        if n == 0 {
            return Err(Error::NoTokens);
        }
        let nf = net.numeric_fields();
        let nc = net.categorical_fields();
        let expected = n.checked_mul(nf).ok_or(Error::TooManyTokens { n })?;
        if tokens.numeric.len() != expected {
            return Err(Error::FieldCount {
                kind: "numeric",
                expected,
                found: tokens.numeric.len(),
            });
        }
        let expected = n.checked_mul(nc).ok_or(Error::TooManyTokens { n })?;
        if tokens.categorical.len() != expected {
            return Err(Error::FieldCount {
                kind: "categorical",
                expected,
                found: tokens.categorical.len(),
            });
        }
        let tables = &net.embedding().tables;
        if nc > 0 {
            for (token, values) in tokens.categorical.chunks_exact(nc).enumerate() {
                for (field, (&value, table)) in values.iter().zip(tables).enumerate() {
                    if value as usize >= table.rows {
                        return Err(Error::Categorical {
                            token,
                            field,
                            value,
                            values: table.rows,
                        });
                    }
                }
            }
        }

        self.size(net, n)?;

        let d = net.d();
        let mut flops = self.embed(net, tokens);
        let loops = net.loops(n);
        // A pass of an empty block does nothing and counts nothing, so its
        // passes are skipped: R alone never costs time.
        if !net.layers().is_empty() {
            for _ in 0..loops {
                for (layer, (w1t, w2t)) in net.layers().iter().zip(net.ffn()) {
                    if !layer.heads.is_empty() {
                        flops = flops.saturating_add(self.attention(layer, d, n));
                    }
                    flops = flops.saturating_add(self.feed_forward(layer, w1t, w2t, d));
                }
            }
        }
        flops = flops.saturating_add(self.readout(net, d));
        Ok(Run {
            out: &self.out,
            loops,
            flops,
        })
    }

    /// Sets every buffer's length for `net` over n tokens; capacity only
    /// grows. Fails when a length overflows or its allocation fails, every
    /// buffer then holding what it held.
    fn size(&mut self, net: &Net, n: usize) -> Result<(), Error> {
        let d = net.d();
        let dk = net.layers().iter().map(|l| l.d_k).max().unwrap_or(0);
        let width = net
            .layers()
            .iter()
            .map(|l| l.heads.len().saturating_mul(l.d_k))
            .max()
            .unwrap_or(0);
        let dh = net.layers().iter().map(|l| l.d_hidden()).max().unwrap_or(0);
        let per_token = |w: usize| n.checked_mul(w).ok_or(Error::TooManyTokens { n });
        let lens = [
            per_token(d)?,
            per_token(dk)?,
            per_token(dk)?,
            per_token(dk)?,
            per_token(width)?,
            n,
            dk,
            dh,
            d,
            net.out_len(),
        ];
        let mut bufs = [
            &mut self.h,
            &mut self.q,
            &mut self.kt,
            &mut self.v,
            &mut self.cat,
            &mut self.scores,
            &mut self.acc,
            &mut self.u,
            &mut self.f,
            &mut self.out,
        ];
        for (buf, &len) in bufs.iter_mut().zip(&lens) {
            buf.try_reserve(len.saturating_sub(buf.len()))
                .map_err(|_| Error::TooManyTokens { n })?;
        }
        for (buf, &len) in bufs.iter_mut().zip(&lens) {
            buf.clear();
            buf.resize(len, 0.0);
        }
        Ok(())
    }

    /// h0 = bias + Σ x_f·E_f + Σ T_c[value], terms added in field order.
    fn embed(&mut self, net: &Net, tokens: Tokens<'_>) -> u64 {
        let e = net.embedding();
        let d = net.d();
        let nf = net.numeric_fields();
        let nc = net.categorical_fields();
        let mut flops = 0u64;
        for (t, h) in self.h.chunks_exact_mut(d).enumerate() {
            h.copy_from_slice(&e.bias);
            let numeric = tokens.numeric.iter().skip(t * nf).take(nf);
            for (&x, row) in numeric.zip(e.numeric.data.chunks_exact(d)) {
                for (hc, &w) in h.iter_mut().zip(row) {
                    *hc += x * w;
                }
            }
            let categorical = tokens.categorical.iter().skip(t * nc).take(nc);
            for (&value, table) in categorical.zip(&e.tables) {
                let row = table.data.chunks_exact(d).nth(value as usize);
                for (hc, &w) in h.iter_mut().zip(row.into_iter().flatten()) {
                    *hc += w;
                }
            }
            flops = flops.saturating_add(embed_flops(d as u64, nf as u64, nc as u64));
        }
        flops
    }

    /// h ← h + concat_heads(softmax(Q·Kᵀ·scale + mask)·V)·W_O. Every product
    /// of n here is at most one [`Runner::size`] checked.
    fn attention(&mut self, layer: &Layer, d: usize, n: usize) -> u64 {
        let dk = layer.d_k;
        let width = layer.heads.len() * dk;
        let h = self.h.get_mut(..n * d).unwrap_or_default();
        let qs = self.q.get_mut(..n * dk).unwrap_or_default();
        let kt = self.kt.get_mut(..n * dk).unwrap_or_default();
        let vs = self.v.get_mut(..n * dk).unwrap_or_default();
        let cats = self.cat.get_mut(..n * width).unwrap_or_default();
        let acc = self.acc.get_mut(..dk).unwrap_or_default();
        let mut flops = 0u64;
        for (hi, head) in layer.heads.iter().enumerate() {
            for (t, ((ht, q), v)) in h
                .chunks_exact(d)
                .zip(qs.chunks_exact_mut(dk))
                .zip(vs.chunks_exact_mut(dk))
                .enumerate()
            {
                project(ht, &head.q, q);
                project(ht, &head.k, acc);
                for (&k, row) in acc.iter().zip(kt.chunks_exact_mut(n)) {
                    if let Some(slot) = row.get_mut(t) {
                        *slot = k;
                    }
                }
                project(ht, &head.v, v);
            }
            flops = flops.saturating_add((n as u64).saturating_mul(qkv_flops(d as u64, dk as u64)));
            for (i, (q, cat)) in qs
                .chunks_exact(dk)
                .zip(cats.chunks_exact_mut(width))
                .enumerate()
            {
                let keys = match head.mask {
                    Mask::None => n,
                    Mask::Causal => i + 1,
                };
                let s = self.scores.get_mut(..keys).unwrap_or_default();
                s.fill(0.0);
                for (&qc, krow) in q.iter().zip(kt.chunks_exact(n)) {
                    for (sj, &kj) in s.iter_mut().zip(krow) {
                        *sj += qc * kj;
                    }
                }
                let mut max = f64::NEG_INFINITY;
                for sj in s.iter_mut() {
                    *sj *= head.scale;
                    if *sj > max {
                        max = *sj;
                    }
                }
                for sj in s.iter_mut() {
                    *sj = exp(*sj - max);
                }
                let mut sum = 0.0;
                acc.fill(0.0);
                for (&e, v) in s.iter().zip(vs.chunks_exact(dk)) {
                    sum += e;
                    for (a, &vc) in acc.iter_mut().zip(v) {
                        *a += e * vc;
                    }
                }
                if let Some(dst) = cat.chunks_exact_mut(dk).nth(hi) {
                    for (o, &a) in dst.iter_mut().zip(acc.iter()) {
                        *o = a / sum;
                    }
                }
                flops = flops.saturating_add(query_flops(keys as u64, dk as u64));
            }
        }
        for (ht, cat) in h.chunks_exact_mut(d).zip(cats.chunks_exact(width)) {
            project(cat, &layer.o, &mut self.f);
            for (hc, &fc) in ht.iter_mut().zip(&self.f) {
                *hc += fc;
            }
        }
        flops.saturating_add((n as u64).saturating_mul(out_flops(
            d as u64,
            layer.heads.len() as u64,
            dk as u64,
        )))
    }

    /// h ← h + (W2·ReLU(W1·h + b1) + b2), token by token.
    fn feed_forward(&mut self, layer: &Layer, w1t: &Matrix, w2t: &Matrix, d: usize) -> u64 {
        let dh = layer.d_hidden();
        let u = self.u.get_mut(..dh).unwrap_or_default();
        let mut tokens = 0u64;
        for h in self.h.chunks_exact_mut(d) {
            project(h, w1t, u);
            for (uj, &b) in u.iter_mut().zip(&layer.b1) {
                let a = *uj + b;
                *uj = if a > 0.0 { a } else { 0.0 };
            }
            project(u, w2t, &mut self.f);
            for ((hc, &fc), &b) in h.iter_mut().zip(&self.f).zip(&layer.b2) {
                *hc += fc + b;
            }
            tokens += 1;
        }
        tokens.saturating_mul(ffn_flops(d as u64, dh as u64))
    }

    /// out = W_r·h_final[0] + b_r.
    fn readout(&mut self, net: &Net, d: usize) -> u64 {
        let r = net.readout();
        let h0 = self.h.get(..d).unwrap_or_default();
        for ((o, row), &b) in self.out.iter_mut().zip(r.w.data.chunks_exact(d)).zip(&r.b) {
            let mut acc = 0.0;
            for (&w, &x) in row.iter().zip(h0) {
                acc += w * x;
            }
            let v = acc + b;
            *o = if v.is_nan() { f64::NAN } else { v };
        }
        readout_flops(d as u64, self.out.len() as u64)
    }
}

/// out = x·W for W of x.len() rows: each output a sum from 0.0 over the
/// rows in order.
fn project(x: &[f64], w: &Matrix, out: &mut [f64]) {
    out.fill(0.0);
    if w.cols == 0 {
        return;
    }
    for (&xi, row) in x.iter().zip(w.data.chunks_exact(w.cols)) {
        for (o, &wv) in out.iter_mut().zip(row) {
            *o += xi * wv;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{Embedding, Layer, Loops, Readout};

    #[test]
    fn a_repeated_run_keeps_its_buffers() {
        let d = 8;
        let net = Net::new(
            d,
            Embedding::zeros(d, 1, &[]),
            vec![Layer::zeros(d, 2, 4, 16, Mask::None)],
            Loops::fixed(3),
            Readout {
                w: Matrix::zeros(1, d),
                b: vec![0.0],
            },
        )
        .unwrap();
        let x = [0.5; 10];
        let tokens = Tokens {
            n: 10,
            numeric: &x,
            categorical: &[],
        };
        let mut runner = Runner::new();
        runner.run(&net, tokens).unwrap();
        let ptrs = |r: &Runner| {
            [
                r.h.as_ptr(),
                r.q.as_ptr(),
                r.kt.as_ptr(),
                r.v.as_ptr(),
                r.cat.as_ptr(),
                r.scores.as_ptr(),
                r.acc.as_ptr(),
                r.u.as_ptr(),
                r.f.as_ptr(),
                r.out.as_ptr(),
            ]
        };
        let before = ptrs(&runner);
        runner.run(&net, tokens).unwrap();
        let short = Tokens {
            n: 4,
            numeric: &x[..4],
            categorical: &[],
        };
        runner.run(&net, short).unwrap();
        runner.run(&net, tokens).unwrap();
        assert_eq!(before, ptrs(&runner));
    }
}
