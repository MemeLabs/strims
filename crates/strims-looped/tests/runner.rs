// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The runner through its public API: what a zero block and a hand-written
//! attention head compute, the loop rule, the FLOP count, repeatability and
//! the input errors.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod common;

use common::{Gen, random_net, random_tokens};
use strims_looped::{
    EXP_FLOPS, Embedding, Error, Head, Layer, Loops, Mask, Matrix, Net, Readout, Runner, Tokens,
};

fn bits(v: &[f64]) -> Vec<u64> {
    v.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn a_zero_block_returns_the_readout_of_the_embedding() {
    let mut g = Gen(1);
    let d = 6;
    let embedding = Embedding {
        bias: g.vector(d, 1.0),
        numeric: g.matrix(2, d, 1.0),
        tables: vec![g.matrix(3, d, 1.0)],
    };
    let readout = Readout {
        w: g.matrix(2, d, 1.0),
        b: g.vector(2, 1.0),
    };
    let zero_block = vec![
        Layer::zeros(d, 2, 3, 5, Mask::None),
        Layer::zeros(d, 1, 4, 0, Mask::Causal),
        Layer::zeros(d, 0, 1, 7, Mask::None),
    ];
    let loops = Loops {
        c: 3,
        lin: 1,
        div: 2,
        log2: 1,
    };
    let net = Net::new(d, embedding.clone(), zero_block, loops, readout.clone()).unwrap();
    let x = [0.25, -1.5, 3.0, 0.125, 2.0, -0.75, 1.0, 1.0];
    let c = [2, 0, 1, 2];
    let tokens = Tokens {
        n: 4,
        numeric: &x,
        categorical: &c,
    };

    let mut h0 = embedding.bias.clone();
    for (f, &xf) in x[..2].iter().enumerate() {
        for (j, hj) in h0.iter_mut().enumerate() {
            *hj += xf * embedding.numeric.get(f, j).unwrap();
        }
    }
    for (j, hj) in h0.iter_mut().enumerate() {
        *hj += embedding.tables[0].get(2, j).unwrap();
    }
    let expected: Vec<f64> = (0..2)
        .map(|o| {
            let mut acc = 0.0;
            for (j, hj) in h0.iter().enumerate() {
                acc += readout.w.get(o, j).unwrap() * hj;
            }
            acc + readout.b[o]
        })
        .collect();

    let mut runner = Runner::new();
    let run = runner.run(&net, tokens).unwrap();
    assert_eq!(run.loops, 3 + 2 + 2);
    assert_eq!(bits(run.out), bits(&expected));

    let bare = Net::new(d, embedding, vec![], loops, readout).unwrap();
    let mut runner = Runner::new();
    assert_eq!(
        bits(runner.run(&bare, tokens).unwrap().out),
        bits(&expected)
    );
}

/// d = 4: [1, key, value, copy]. One head of d_k = 1 scores token j by
/// scale·key_j and moves its value into the copy dimension; the readout
/// reads the copy. Keys differ by at least 1, so at scale 1000 every other
/// weight is e^−1000, which is 0: the copy is exact.
fn copy_net(mask: Mask) -> Net {
    let d = 4;
    let mut numeric = Matrix::zeros(2, d);
    numeric.data[1] = 1.0;
    numeric.data[d + 2] = 1.0;
    let mut q = Matrix::zeros(d, 1);
    q.data[0] = 1.0;
    let mut k = Matrix::zeros(d, 1);
    k.data[1] = 1.0;
    let mut v = Matrix::zeros(d, 1);
    v.data[2] = 1.0;
    let mut o = Matrix::zeros(1, d);
    o.data[3] = 1.0;
    let layer = Layer {
        d_k: 1,
        heads: vec![Head {
            q,
            k,
            v,
            scale: 1000.0,
            mask,
        }],
        o,
        w1: Matrix::zeros(1, d),
        b1: vec![0.0],
        w2: Matrix::zeros(d, 1),
        b2: vec![0.0; d],
    };
    let embedding = Embedding {
        bias: vec![1.0, 0.0, 0.0, 0.0],
        numeric,
        tables: vec![],
    };
    let readout = Readout {
        w: Matrix::from_fn(1, d, |_, c| if c == 3 { 1.0 } else { 0.0 }),
        b: vec![0.0],
    };
    Net::new(d, embedding, vec![layer], Loops::fixed(1), readout).unwrap()
}

const KEYS: [f64; 7] = [3.0, 1.0, 6.0, 0.0, 5.0, 2.0, 4.0];

fn copy_tokens() -> Vec<f64> {
    KEYS.iter()
        .enumerate()
        .flat_map(|(t, &key)| [key, 10.5 * (t as f64 + 1.0)])
        .collect()
}

#[test]
fn one_head_copies_the_value_of_the_largest_key_into_the_query() {
    let net = copy_net(Mask::None);
    let x = copy_tokens();
    let mut runner = Runner::new();
    let run = runner
        .run(
            &net,
            Tokens {
                n: 7,
                numeric: &x,
                categorical: &[],
            },
        )
        .unwrap();
    assert_eq!(run.out, &[10.5 * 3.0]);
    for h in runner.hidden().as_chunks::<4>().0 {
        assert_eq!(h[3], 10.5 * 3.0);
    }
}

#[test]
fn a_causal_head_copies_from_the_largest_key_at_or_before_each_token() {
    let net = copy_net(Mask::Causal);
    let x = copy_tokens();
    let mut runner = Runner::new();
    let run = runner
        .run(
            &net,
            Tokens {
                n: 7,
                numeric: &x,
                categorical: &[],
            },
        )
        .unwrap();
    assert_eq!(run.out, &[10.5]);
    for (i, h) in runner.hidden().as_chunks::<4>().0.iter().enumerate() {
        let best = (0..=i)
            .max_by(|&a, &b| KEYS[a].total_cmp(&KEYS[b]))
            .unwrap();
        assert_eq!(h[3], 10.5 * (best as f64 + 1.0), "token {i}");
    }
}

#[test]
fn a_net_without_layers_takes_no_passes_whatever_its_loops() {
    let d = 2;
    let loops = Loops {
        c: u32::MAX,
        lin: u32::MAX,
        div: 1,
        log2: u32::MAX,
    };
    let net = Net::new(
        d,
        Embedding {
            bias: vec![0.5, -1.0],
            numeric: Matrix::from_fn(1, d, |_, c| c as f64 + 1.0),
            tables: vec![],
        },
        vec![],
        loops,
        Readout {
            w: Matrix::from_fn(1, d, |_, _| 1.0),
            b: vec![0.25],
        },
    )
    .unwrap();
    let n = 3;
    let mut runner = Runner::new();
    let run = runner
        .run(
            &net,
            Tokens {
                n,
                numeric: &[2.0, 0.0, 0.0],
                categorical: &[],
            },
        )
        .unwrap();
    // R = c + lin·3 + log2·2.
    assert_eq!(run.loops, 6 * u64::from(u32::MAX));
    assert_eq!(run.flops, net.flops(n));
    assert_eq!(run.flops, 3 * 4 + 5);
    assert_eq!(run.out, &[(0.5 + 2.0) + (-1.0 + 4.0) + 0.25]);
}

#[test]
fn a_run_too_long_for_its_buffers_is_refused() {
    let d = 4;
    let readout = Readout {
        w: Matrix::zeros(1, d),
        b: vec![0.0],
    };
    let bare = Net::new(
        d,
        Embedding {
            bias: vec![1.0, 2.0, 3.0, 4.0],
            numeric: Matrix::zeros(0, d),
            tables: vec![],
        },
        vec![Layer::zeros(d, 1, 2, 4, Mask::None)],
        Loops::fixed(1),
        readout.clone(),
    )
    .unwrap();
    let mut runner = Runner::new();
    let tokens = |n| Tokens {
        n,
        numeric: &[],
        categorical: &[],
    };
    runner.run(&bare, tokens(3)).unwrap();
    let hidden = bits(runner.hidden());
    // n·d overflows usize; then n·d fits, but not as bytes.
    for n in [usize::MAX, usize::MAX / d] {
        assert_eq!(
            runner.run(&bare, tokens(n)).unwrap_err(),
            Error::TooManyTokens { n }
        );
        assert_eq!(bits(runner.hidden()), hidden);
    }
    assert_eq!(bits(runner.run(&bare, tokens(3)).unwrap().out), [0]);
    assert_eq!(bits(runner.hidden()), hidden);

    let numeric = Net::new(
        d,
        Embedding::zeros(d, 2, &[]),
        vec![],
        Loops::fixed(1),
        readout,
    )
    .unwrap();
    assert_eq!(
        runner.run(&numeric, tokens(usize::MAX)).unwrap_err(),
        Error::TooManyTokens { n: usize::MAX }
    );
}

#[test]
fn loops_follow_the_rule() {
    let l = Loops {
        c: 2,
        lin: 1,
        div: 16,
        log2: 1,
    };
    let cases = [
        (1, 3),
        (2, 4),
        (3, 5),
        (16, 7),
        (17, 9),
        (64, 12),
        (400, 36),
    ];
    for (n, r) in cases {
        assert_eq!(l.count(n), r, "n = {n}");
    }
    assert_eq!(Loops::fixed(5).count(1000), 5);
    let big = Loops {
        c: u32::MAX,
        lin: u32::MAX,
        div: 1,
        log2: u32::MAX,
    };
    assert_eq!(big.count(usize::MAX), u64::MAX);
}

/// d = 2, one numeric and one categorical field, one layer of one head
/// (d_k = 1, d_hidden = 1), one output, R = 1, n = 2. Embedding 2·(4 + 2);
/// Q, K, V 2·6·2; pairs (4 + 4 + EXP) each; divisions 2; W_O and residual
/// 2·(4 + 2); feed-forward 2·(1·6 + 2·4); readout 2·2 + 1.
#[test]
fn flops_of_a_small_net_by_hand() {
    for (mask, pairs, loops) in [(Mask::None, 4, 1), (Mask::Causal, 3, 1), (Mask::None, 4, 3)] {
        let d = 2;
        let net = Net::new(
            d,
            Embedding::zeros(d, 1, &[2]),
            vec![Layer::zeros(d, 1, 1, 1, mask)],
            Loops::fixed(loops),
            Readout {
                w: Matrix::zeros(1, d),
                b: vec![0.0],
            },
        )
        .unwrap();
        let block = 24 + pairs * (8 + EXP_FLOPS) + 2 + 12 + 28;
        let expected = 12 + u64::from(loops) * block + 5;
        assert_eq!(net.flops(2), expected);
        let mut runner = Runner::new();
        let run = runner
            .run(
                &net,
                Tokens {
                    n: 2,
                    numeric: &[1.0, 2.0],
                    categorical: &[0, 1],
                },
            )
            .unwrap();
        assert_eq!(run.flops, expected);
    }
}

#[test]
fn a_run_counts_the_flops_its_net_predicts() {
    let mut g = Gen(7);
    let tables = [3, 5];
    let net = random_net(
        &mut g,
        8,
        2,
        &tables,
        &[(2, 4, 16), (0, 1, 8), (3, 2, 0)],
        Loops {
            c: 1,
            lin: 1,
            div: 4,
            log2: 1,
        },
        3,
    );
    let mut runner = Runner::new();
    for n in [1, 2, 5, 9, 16] {
        let (x, c) = random_tokens(&mut g, n, 2, &tables);
        let run = runner
            .run(
                &net,
                Tokens {
                    n,
                    numeric: &x,
                    categorical: &c,
                },
            )
            .unwrap();
        assert_eq!(run.loops, net.loops(n));
        assert_eq!(run.flops, net.flops(n), "n = {n}");
    }
}

#[test]
fn the_same_input_gives_the_same_bits() {
    let mut g = Gen(11);
    let tables = [4];
    let net = random_net(
        &mut g,
        16,
        3,
        &tables,
        &[(4, 4, 32), (2, 8, 16)],
        Loops::fixed(4),
        2,
    );
    let (x, c) = random_tokens(&mut g, 12, 3, &tables);
    let tokens = Tokens {
        n: 12,
        numeric: &x,
        categorical: &c,
    };
    let (x2, c2) = random_tokens(&mut g, 30, 3, &tables);
    let other = Tokens {
        n: 30,
        numeric: &x2,
        categorical: &c2,
    };
    let mut runner = Runner::new();
    let first = bits(runner.run(&net, tokens).unwrap().out);
    let hidden = bits(runner.hidden());
    assert_eq!(bits(runner.run(&net, tokens).unwrap().out), first);
    runner.run(&net, other).unwrap();
    assert_eq!(bits(runner.run(&net, tokens).unwrap().out), first);
    assert_eq!(bits(runner.hidden()), hidden);
    let mut fresh = Runner::new();
    assert_eq!(bits(fresh.run(&net, tokens).unwrap().out), first);
}

/// The bits a fixed net computes, pinned so the numerics (the operations
/// and their order) can't change by accident; a deliberate change updates
/// them.
#[test]
fn a_fixed_net_keeps_its_output_bits() {
    let mut g = Gen(2026);
    let tables = [3];
    let net = random_net(
        &mut g,
        8,
        2,
        &tables,
        &[(2, 4, 16), (1, 4, 8)],
        Loops {
            c: 1,
            lin: 1,
            div: 8,
            log2: 1,
        },
        2,
    );
    let (x, c) = random_tokens(&mut g, 10, 2, &tables);
    let mut runner = Runner::new();
    let run = runner
        .run(
            &net,
            Tokens {
                n: 10,
                numeric: &x,
                categorical: &c,
            },
        )
        .unwrap();
    assert_eq!(
        bits(run.out),
        [4611341753480289415, 4620386491694300399],
        "{:?}",
        run.out
    );
}

#[test]
fn an_overflowing_net_reads_canonical_nan() {
    let d = 2;
    let mut layer = Layer::zeros(d, 1, 1, 0, Mask::None);
    layer.heads[0].q = Matrix::from_fn(d, 1, |_, _| 1e300);
    layer.heads[0].k = Matrix::from_fn(d, 1, |_, _| 1e300);
    layer.heads[0].v = Matrix::from_fn(d, 1, |_, _| 1.0);
    layer.o = Matrix::from_fn(1, d, |_, _| 1.0);
    let net = Net::new(
        d,
        Embedding {
            bias: vec![1e10, 1e10],
            numeric: Matrix::zeros(0, d),
            tables: vec![],
        },
        vec![layer],
        Loops::fixed(1),
        Readout {
            w: Matrix::from_fn(1, d, |_, _| 1.0),
            b: vec![0.0],
        },
    )
    .unwrap();
    let mut runner = Runner::new();
    let run = runner
        .run(
            &net,
            Tokens {
                n: 3,
                numeric: &[],
                categorical: &[],
            },
        )
        .unwrap();
    assert_eq!(run.out[0].to_bits(), f64::NAN.to_bits());
}

#[test]
fn bad_input_is_refused_before_any_work() {
    let d = 4;
    let net = Net::new(
        d,
        Embedding::zeros(d, 1, &[3, 2]),
        vec![Layer::zeros(d, 1, 2, 4, Mask::None)],
        Loops::fixed(1),
        Readout {
            w: Matrix::zeros(1, d),
            b: vec![0.0],
        },
    )
    .unwrap();
    let mut runner = Runner::new();
    let empty = Tokens {
        n: 0,
        numeric: &[],
        categorical: &[],
    };
    assert_eq!(runner.run(&net, empty).unwrap_err(), Error::NoTokens);
    let short = Tokens {
        n: 2,
        numeric: &[1.0],
        categorical: &[0, 0, 0, 0],
    };
    assert_eq!(
        runner.run(&net, short).unwrap_err(),
        Error::FieldCount {
            kind: "numeric",
            expected: 2,
            found: 1
        }
    );
    let long = Tokens {
        n: 2,
        numeric: &[1.0, 2.0],
        categorical: &[0, 0, 0],
    };
    assert_eq!(
        runner.run(&net, long).unwrap_err(),
        Error::FieldCount {
            kind: "categorical",
            expected: 4,
            found: 3
        }
    );
    let out_of_range = Tokens {
        n: 2,
        numeric: &[1.0, 2.0],
        categorical: &[2, 1, 0, 2],
    };
    assert_eq!(
        runner.run(&net, out_of_range).unwrap_err(),
        Error::Categorical {
            token: 1,
            field: 1,
            value: 2,
            values: 2
        }
    );
    assert!(runner.hidden().is_empty());
}

#[test]
fn a_net_with_mismatched_shapes_is_refused() {
    let d = 4;
    let readout = Readout {
        w: Matrix::zeros(1, d),
        b: vec![0.0],
    };
    let mut layer = Layer::zeros(d, 2, 2, 4, Mask::None);
    layer.o = Matrix::zeros(3, d);
    let err = Net::new(
        d,
        Embedding::zeros(d, 1, &[]),
        vec![layer],
        Loops::fixed(1),
        readout.clone(),
    )
    .unwrap_err();
    assert!(
        matches!(&err, Error::Weights { path, .. } if path == "layers[0].o"),
        "{err}"
    );
    let mut layer = Layer::zeros(d, 1, 2, 4, Mask::None);
    layer.heads[0].v.data.pop();
    let err = Net::new(
        d,
        Embedding::zeros(d, 1, &[]),
        vec![layer],
        Loops::fixed(1),
        readout,
    )
    .unwrap_err();
    assert!(
        matches!(&err, Error::Weights { path, .. } if path == "layers[0].heads[0].v"),
        "{err}"
    );
}
