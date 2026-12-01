// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A net's weights, their validation, its loop rule and its cost.

use std::collections::BTreeMap;

use strims_base::math::EXP_FLOPS;

use crate::Error;

/// A row-major matrix: entry (r, c) is `data[r * cols + c]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Matrix {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f64>,
}

impl Matrix {
    /// A rows × cols matrix of zeros.
    pub fn zeros(rows: usize, cols: usize) -> Self {
        Matrix {
            rows,
            cols,
            data: vec![0.0; rows.saturating_mul(cols)],
        }
    }

    /// A rows × cols matrix whose entry (r, c) is `f(r, c)`.
    pub fn from_fn(rows: usize, cols: usize, mut f: impl FnMut(usize, usize) -> f64) -> Self {
        let mut data = Vec::with_capacity(rows.saturating_mul(cols));
        for r in 0..rows {
            for c in 0..cols {
                data.push(f(r, c));
            }
        }
        Matrix { rows, cols, data }
    }

    /// Entry (r, c), or `None` outside the matrix.
    pub fn get(&self, r: usize, c: usize) -> Option<f64> {
        if r < self.rows && c < self.cols {
            let i = r.checked_mul(self.cols)?.checked_add(c)?;
            self.data.get(i).copied()
        } else {
            None
        }
    }

    fn transpose(&self) -> Matrix {
        Matrix::from_fn(self.cols, self.rows, |r, c| self.get(c, r).unwrap_or(0.0))
    }

    fn check(&self, path: &str, rows: usize, cols: usize) -> Result<(), Error> {
        if self.rows != rows || self.cols != cols {
            return Err(Error::weights(
                path,
                format!(
                    "shape [{}, {}], expected [{rows}, {cols}]",
                    self.rows, self.cols
                ),
            ));
        }
        if self.data.len() != rows.saturating_mul(cols) {
            return Err(Error::weights(
                path,
                format!("{} values for shape [{rows}, {cols}]", self.data.len()),
            ));
        }
        check_finite(path, &self.data)
    }
}

fn check_vector(path: &str, v: &[f64], len: usize) -> Result<(), Error> {
    if v.len() != len {
        return Err(Error::weights(
            path,
            format!("shape [{}], expected [{len}]", v.len()),
        ));
    }
    check_finite(path, v)
}

fn check_finite(path: &str, v: &[f64]) -> Result<(), Error> {
    match v.iter().position(|x| !x.is_finite()) {
        Some(i) => Err(Error::weights(path, format!("value {i} is not finite"))),
        None => Ok(()),
    }
}

/// Which keys a head's query may attend to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mask {
    /// Every token attends to every token.
    #[default]
    None,
    /// Token i attends to tokens j ≤ i.
    Causal,
}

/// The default attention scale for keys of `d_k` dimensions, 1/√d_k
/// (IEEE square root and division, both correctly rounded on every target).
pub fn default_scale(d_k: usize) -> f64 {
    1.0 / (d_k as f64).sqrt()
}

/// One attention head: `q`, `k` and `v` are d × d_k, applied as h·W.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub q: Matrix,
    pub k: Matrix,
    pub v: Matrix,
    /// Multiplies every score q·k before the softmax.
    pub scale: f64,
    pub mask: Mask,
}

impl Head {
    /// A head at the default scale, 1/√d_k with d_k = `k.cols`.
    pub fn new(q: Matrix, k: Matrix, v: Matrix, mask: Mask) -> Self {
        let scale = default_scale(k.cols);
        Head {
            q,
            k,
            v,
            scale,
            mask,
        }
    }
}

/// One layer of the shared block: attention, then a ReLU feed-forward, each
/// added to the residual stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// Each head's query, key and value width.
    pub d_k: usize,
    pub heads: Vec<Head>,
    /// (heads·d_k) × d, applied to the heads' outputs concatenated in order.
    pub o: Matrix,
    /// d_hidden × d, applied as W1·h.
    pub w1: Matrix,
    /// d_hidden.
    pub b1: Vec<f64>,
    /// d × d_hidden, applied as W2·u.
    pub w2: Matrix,
    /// d.
    pub b2: Vec<f64>,
}

impl Layer {
    /// A layer of zero weights: it leaves the residual stream as it is. Its
    /// heads take the default scale and `mask`.
    pub fn zeros(d: usize, heads: usize, d_k: usize, d_hidden: usize, mask: Mask) -> Self {
        Layer {
            d_k,
            heads: (0..heads)
                .map(|_| {
                    Head::new(
                        Matrix::zeros(d, d_k),
                        Matrix::zeros(d, d_k),
                        Matrix::zeros(d, d_k),
                        mask,
                    )
                })
                .collect(),
            o: Matrix::zeros(heads.saturating_mul(d_k), d),
            w1: Matrix::zeros(d_hidden, d),
            b1: vec![0.0; d_hidden],
            w2: Matrix::zeros(d, d_hidden),
            b2: vec![0.0; d],
        }
    }

    /// The feed-forward's hidden width.
    pub fn d_hidden(&self) -> usize {
        self.b1.len()
    }
}

/// The token embedding: h0 = bias + Σ_f x_f·`numeric` row f + Σ_c `tables[c]`
/// row value_c.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedding {
    /// d.
    pub bias: Vec<f64>,
    /// One row of d per numeric field.
    pub numeric: Matrix,
    /// One table per categorical field, one row of d per value.
    pub tables: Vec<Matrix>,
}

impl Embedding {
    /// Zero weights for `numeric` numeric fields and categorical fields of
    /// `tables[c]` values each.
    pub fn zeros(d: usize, numeric: usize, tables: &[usize]) -> Self {
        Embedding {
            bias: vec![0.0; d],
            numeric: Matrix::zeros(numeric, d),
            tables: tables.iter().map(|&v| Matrix::zeros(v, d)).collect(),
        }
    }
}

/// The readout: out = w·h_final\[0\] + b.
#[derive(Debug, Clone, PartialEq)]
pub struct Readout {
    /// out × d.
    pub w: Matrix,
    /// out.
    pub b: Vec<f64>,
}

/// The loop rule: a run over n tokens applies the block
/// R = c + lin·⌈n/div⌉ + log2·⌈log₂ n⌉ times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loops {
    pub c: u32,
    pub lin: u32,
    /// At least 1.
    pub div: u32,
    pub log2: u32,
}

impl Loops {
    /// A fixed count: R = c whatever n.
    pub fn fixed(c: u32) -> Self {
        Loops {
            c,
            lin: 0,
            div: 1,
            log2: 0,
        }
    }

    /// R for n tokens, saturating at `u64::MAX`.
    pub fn count(&self, n: usize) -> u64 {
        let n = n as u64;
        let div = u64::from(self.div.max(1));
        let lin = u64::from(self.lin).saturating_mul(n.div_ceil(div));
        let log2 = u64::from(self.log2).saturating_mul(ceil_log2(n));
        u64::from(self.c).saturating_add(lin).saturating_add(log2)
    }
}

/// ⌈log₂ n⌉, 0 for n ≤ 1.
fn ceil_log2(n: u64) -> u64 {
    if n <= 1 {
        0
    } else {
        u64::from(u64::BITS - (n - 1).leading_zeros())
    }
}

/// A validated net: every shape agrees with its dimensions and every weight
/// is finite. It carries its weights file's notes ([`Net::meta`]), which no
/// run reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Net {
    d: usize,
    embedding: Embedding,
    layers: Vec<Layer>,
    loops: Loops,
    readout: Readout,
    /// The string values of the weights file's `meta` object, by key.
    meta: BTreeMap<String, String>,
    /// Per layer, W1 and W2 transposed (d × d_hidden and d_hidden × d), so
    /// the feed-forward reads its weights in order.
    ffn: Vec<(Matrix, Matrix)>,
}

impl Net {
    /// Checks every shape against `d`, the embedding's fields, each layer's
    /// `d_k` and d_hidden (`b1`'s length) and the readout's length, and every
    /// weight for finiteness.
    pub fn new(
        d: usize,
        embedding: Embedding,
        layers: Vec<Layer>,
        loops: Loops,
        readout: Readout,
    ) -> Result<Self, Error> {
        if d == 0 {
            return Err(Error::weights("d", "must be at least 1"));
        }
        check_vector("embedding.bias", &embedding.bias, d)?;
        embedding
            .numeric
            .check("embedding.numeric", embedding.numeric.rows, d)?;
        for (c, t) in embedding.tables.iter().enumerate() {
            let path = format!("embedding.tables[{c}]");
            if t.rows == 0 {
                return Err(Error::weights(path, "a table needs at least one value"));
            }
            t.check(&path, t.rows, d)?;
        }
        for (l, layer) in layers.iter().enumerate() {
            let dk = layer.d_k;
            if dk == 0 {
                return Err(Error::weights(
                    format!("layers[{l}].d_k"),
                    "must be at least 1",
                ));
            }
            for (h, head) in layer.heads.iter().enumerate() {
                let p = format!("layers[{l}].heads[{h}]");
                head.q.check(&format!("{p}.q"), d, dk)?;
                head.k.check(&format!("{p}.k"), d, dk)?;
                head.v.check(&format!("{p}.v"), d, dk)?;
                if !head.scale.is_finite() {
                    return Err(Error::weights(format!("{p}.scale"), "is not finite"));
                }
            }
            let dh = layer.d_hidden();
            let p = format!("layers[{l}]");
            layer
                .o
                .check(&format!("{p}.o"), layer.heads.len().saturating_mul(dk), d)?;
            layer.w1.check(&format!("{p}.w1"), dh, d)?;
            check_vector(&format!("{p}.b1"), &layer.b1, dh)?;
            layer.w2.check(&format!("{p}.w2"), d, dh)?;
            check_vector(&format!("{p}.b2"), &layer.b2, d)?;
        }
        if loops.div == 0 {
            return Err(Error::weights("loops.div", "must be at least 1"));
        }
        let out = readout.b.len();
        if out == 0 {
            return Err(Error::weights("readout.b", "the readout needs an output"));
        }
        readout.w.check("readout.w", out, d)?;
        check_vector("readout.b", &readout.b, out)?;
        let ffn = layers
            .iter()
            .map(|l| (l.w1.transpose(), l.w2.transpose()))
            .collect();
        Ok(Net {
            d,
            embedding,
            layers,
            loops,
            readout,
            meta: BTreeMap::new(),
            ffn,
        })
    }

    /// The net with the note `key` set to `value` ([`Net::meta`]).
    pub fn with_meta(mut self, key: &str, value: &str) -> Net {
        self.meta.insert(key.to_owned(), value.to_owned());
        self
    }

    /// The note `key`: the string the weights file's `meta` object holds at
    /// that key, `None` where it holds none (no `meta`, a `meta` that isn't
    /// an object, no such key, or a value that isn't a string).
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.meta.get(key).map(String::as_str)
    }

    /// Every note, in key order.
    pub(crate) fn meta_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.meta.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// The residual stream's width.
    pub fn d(&self) -> usize {
        self.d
    }

    /// How many numeric fields each token carries.
    pub fn numeric_fields(&self) -> usize {
        self.embedding.numeric.rows
    }

    /// How many categorical fields each token carries.
    pub fn categorical_fields(&self) -> usize {
        self.embedding.tables.len()
    }

    /// The readout's length.
    pub fn out_len(&self) -> usize {
        self.readout.b.len()
    }

    /// The embedding's weights.
    pub fn embedding(&self) -> &Embedding {
        &self.embedding
    }

    /// The block's layers, in the order a pass applies them.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The constants of R's rule; [`Net::loops`] evaluates it.
    pub fn loop_rule(&self) -> Loops {
        self.loops
    }

    /// The readout's weights.
    pub fn readout(&self) -> &Readout {
        &self.readout
    }

    pub(crate) fn ffn(&self) -> &[(Matrix, Matrix)] {
        &self.ffn
    }

    /// R, the block's passes over n tokens.
    pub fn loops(&self, n: usize) -> u64 {
        self.loops.count(n)
    }

    /// Every stored f64: matrices, vectors and each head's scale.
    pub fn weight_count(&self) -> usize {
        let e = &self.embedding;
        let tables = e.tables.iter().map(|t| t.data.len());
        let layers = self.layers.iter().flat_map(|l| {
            let heads = l
                .heads
                .iter()
                .flat_map(|h| [h.q.data.len(), h.k.data.len(), h.v.data.len(), 1]);
            heads.chain([
                l.o.data.len(),
                l.w1.data.len(),
                l.b1.len(),
                l.w2.data.len(),
                l.b2.len(),
            ])
        });
        [e.bias.len(), e.numeric.data.len()]
            .into_iter()
            .chain(tables)
            .chain(layers)
            .chain([self.readout.w.data.len(), self.readout.b.len()])
            .fold(0, usize::saturating_add)
    }

    /// The FLOPs a run over n tokens spends, by the crate's counting rule,
    /// saturating at `u64::MAX`. It equals the run's own count.
    pub fn flops(&self, n: usize) -> u64 {
        let d = self.d as u64;
        let fields = embed_flops(
            d,
            self.numeric_fields() as u64,
            self.categorical_fields() as u64,
        );
        let embed = (n as u64).saturating_mul(fields);
        let block = self
            .layers
            .iter()
            .fold(0u64, |acc, l| acc.saturating_add(layer_flops(l, d, n)));
        embed
            .saturating_add(self.loops(n).saturating_mul(block))
            .saturating_add(readout_flops(d, self.out_len() as u64))
    }
}

/// The embedding per token: a multiply-add per dimension for each numeric
/// field, an add per dimension for each categorical one.
pub(crate) fn embed_flops(d: u64, numeric: u64, categorical: u64) -> u64 {
    d.saturating_mul(2)
        .saturating_mul(numeric)
        .saturating_add(d.saturating_mul(categorical))
}

/// The readout: d multiply-adds per output, then its bias.
pub(crate) fn readout_flops(d: u64, out: u64) -> u64 {
    out.saturating_mul(d.saturating_mul(2).saturating_add(1))
}

/// One attended pair: 2·d_k for q·k, 1 to scale, 1 for the max, 1 to
/// subtract it, the exp, 1 for the sum and 2·d_k to weigh v.
fn pair_flops(dk: u64) -> u64 {
    dk.saturating_mul(4).saturating_add(4 + EXP_FLOPS)
}

/// One query's attention over `keys` keys: each pair, then d_k divisions by
/// the sum.
pub(crate) fn query_flops(keys: u64, dk: u64) -> u64 {
    keys.saturating_mul(pair_flops(dk)).saturating_add(dk)
}

/// Q, K and V for one token: 3 projections of d multiply-adds per output.
pub(crate) fn qkv_flops(d: u64, dk: u64) -> u64 {
    d.saturating_mul(dk).saturating_mul(6)
}

/// W_O over the concatenated heads and the residual add, per token.
pub(crate) fn out_flops(d: u64, heads: u64, dk: u64) -> u64 {
    heads
        .saturating_mul(dk)
        .saturating_mul(d)
        .saturating_mul(2)
        .saturating_add(d)
}

/// The feed-forward per token: W1·h (2·d per hidden unit), +b1 and ReLU,
/// then W2·u (2·d_hidden per output), +b2 and the residual add.
pub(crate) fn ffn_flops(d: u64, dh: u64) -> u64 {
    let hidden = dh.saturating_mul(d.saturating_mul(2).saturating_add(2));
    let output = d.saturating_mul(dh.saturating_mul(2).saturating_add(2));
    hidden.saturating_add(output)
}

/// One layer's FLOPs over n tokens, one pass.
fn layer_flops(l: &Layer, d: u64, n: usize) -> u64 {
    let n64 = n as u64;
    let dk = l.d_k as u64;
    let dh = l.d_hidden() as u64;
    let mut f = 0u64;
    if !l.heads.is_empty() {
        for h in &l.heads {
            let pairs = match h.mask {
                Mask::None => n64.saturating_mul(n64),
                Mask::Causal => n64.saturating_mul(n64.saturating_add(1)) / 2,
            };
            f = f
                .saturating_add(n64.saturating_mul(qkv_flops(d, dk)))
                .saturating_add(pairs.saturating_mul(pair_flops(dk)))
                .saturating_add(n64.saturating_mul(dk));
        }
        f = f.saturating_add(n64.saturating_mul(out_flops(d, l.heads.len() as u64, dk)));
    }
    f.saturating_add(n64.saturating_mul(ffn_flops(d, dh)))
}
