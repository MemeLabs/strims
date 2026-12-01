// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The second looped meter's committed weights (`meter/looped2.json`,
//! written by `hack/looped-meter/write_weights2.py`) load as a meter of this
//! schema, within the meter's limits, and the runner reads built readings as
//! the algorithm in write_weights2.py's docstring does.

#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use strims_looped::{Net, Runner, Tokens};
use strims_ppspp::looped_meter::{
    BINS, CATEGORICAL_FIELDS, LoopedMeter, MAX_FLOPS_PER_READING, MAX_TOKENS, NUMERIC_FIELDS, lg,
    numeric_field,
};
use strims_ppspp::uplink_meter::program::{Inputs, read};

const WEIGHTS: &str = include_str!("../meter/looped2.json");

/// The most weights the meter's net may store.
const MAX_WEIGHTS: usize = 20_000;

/// The net's chords of log2 and its search put a reading within this of the
/// algorithm's.
const TOLERANCE: f64 = 0.15;

/// Raw fields by name, each field not named 0.
type Fields = &'static [(&'static str, f64)];

/// A reading built from raw fields: the query's, each link's, and every
/// bin's but its start (bin k starts (k + 1)·0.1 + 0.003 s before the
/// reading), with the budget's cut.
struct Fixed {
    name: &'static str,
    cut: bool,
    query: Fields,
    links: &'static [Fields],
    bins: Fields,
    /// The reading the reference algorithm gives (`algorithm` in
    /// hack/looped-meter/tests/test_write_weights2.py, which checks it).
    want: f64,
}

const FIXED: &[Fixed] = &[
    // A 10 Mbit/s uplink (20.253 octaves), three whole copies' bursts by
    // frames.
    Fixed {
        name: "three links whose bursts interleave",
        cut: true,
        query: &[
            ("q_copies", 2.0),
            ("q_copy_rate", 327680.0),
            ("q_links", 24.0),
            ("q_taken_push_1s", 797352.0),
            ("q_taken_2s", 1594704.0),
            ("q_taken_10s", 7973520.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 265784.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0691),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0691),
            ],
            &[
                ("l_taken_push_1s", 265784.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0691),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0691),
            ],
            &[
                ("l_taken_push_1s", 265784.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0691),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0691),
            ],
        ],
        bins: &[("b_taken_push", 79735.2)],
        want: 20.252457107,
    },
    Fixed {
        name: "a link alone whose second unit stalled, before the cut",
        cut: false,
        query: &[
            ("q_copies", 2.0),
            ("q_copy_rate", 125000.0),
            ("q_links", 1.0),
            ("q_taken_push_1s", 265784.0),
            ("q_taken_2s", 600000.0),
            ("q_taken_10s", 3000000.0),
        ],
        links: &[&[
            ("l_taken_push_1s", 265784.0),
            ("l_base", 0.03),
            ("l_rtt", 0.03),
            ("l_echo_age", 0.2),
            ("l_unit0_bytes", 33824.0),
            ("l_unit0_read_span", 0.9),
            ("l_unit1_bytes", 33824.0),
            ("l_unit1_read_span", 0.07),
        ]],
        bins: &[("b_taken_push", 30000.0)],
        want: 18.685515341,
    },
    Fixed {
        name: "liars at the extremes of their reports beside two links",
        cut: true,
        query: &[
            ("q_copies", 4.0),
            ("q_copy_rate", 327680.0),
            ("q_links", 4.0),
            ("q_taken_push_1s", 400000.0),
            ("q_taken_2s", 1000000.0),
            ("q_taken_10s", 5000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.06),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.07),
            ],
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.06),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.07),
            ],
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.03),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.06),
                ("l_unit1_bytes", 4294967295.0),
                ("l_unit1_read_span", 0.07),
            ],
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.08),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 9223372036854.775),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", -9223372036854.775),
            ],
        ],
        bins: &[("b_taken_push", 50000.0)],
        want: 20.792419725,
    },
    Fixed {
        name: "a standing queue beside a quiet liar's lone unit of a huge read span",
        cut: false,
        query: &[
            ("q_copies", 2.0),
            ("q_copy_rate", 4000.0),
            ("q_links", 5.0),
            ("q_taken_push_1s", 200000.0),
            ("q_taken_2s", 600000.0),
            ("q_taken_10s", 3000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.07),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.16),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.17),
            ],
            &[
                ("l_taken_push_1s", 100000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.07),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.16),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.17),
            ],
            &[("l_base", 0.03), ("l_rtt", 0.07), ("l_echo_age", 0.2)],
            &[("l_base", 0.03), ("l_rtt", 0.07), ("l_echo_age", 0.2)],
            // A span of 1226726605746716825 us, as the tokenizer gives it.
            &[
                ("l_base", 0.03),
                ("l_rtt", 0.07),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 1226726605746.717),
            ],
        ],
        bins: &[
            ("b_unsent_links", 1.0),
            ("b_unsent_sum", 20000.0),
            ("b_taken_push", 30000.0),
        ],
        want: 18.194602975,
    },
    Fixed {
        name: "three links' bursts sent whole in a standing queue",
        cut: true,
        query: &[
            ("q_copies", 22.0),
            ("q_copy_rate", 52500.0),
            ("q_links", 64.0),
            ("q_taken_push_1s", 1200000.0),
            ("q_taken_2s", 2400000.0),
            ("q_taken_10s", 12000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 400000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.09),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0239925),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0239925),
            ],
            &[
                ("l_taken_push_1s", 400000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.09),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0239925),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0239925),
            ],
            &[
                ("l_taken_push_1s", 400000.0),
                ("l_base", 0.03),
                ("l_rtt", 0.09),
                ("l_echo_age", 0.2),
                ("l_unit0_bytes", 33083.0),
                ("l_unit0_read_span", 0.0239925),
                ("l_unit1_bytes", 33083.0),
                ("l_unit1_read_span", 0.0239925),
            ],
        ],
        bins: &[
            ("b_unsent_links", 1.0),
            ("b_unsent_sum", 30000.0),
            ("b_taken_push", 120000.0),
        ],
        want: 20.194602975,
    },
    Fixed {
        name: "no links after a cut",
        cut: true,
        query: &[
            ("q_copies", 1.0),
            ("q_copy_rate", 125000.0),
            ("q_taken_2s", 20000.0),
            ("q_taken_10s", 100000.0),
        ],
        links: &[],
        bins: &[("b_taken_push", 1000.0)],
        want: 16.446153284,
    },
    Fixed {
        name: "a link whose first unit ran at a bucket's peak beside slower ones",
        cut: true,
        query: &[
            ("q_copies", 8.0),
            ("q_copy_rate", 327680.0),
            ("q_links", 24.0),
            ("q_taken_push_1s", 600000.0),
            ("q_taken_2s", 1200000.0),
            ("q_taken_10s", 6000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 150000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.08),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.003),
            ],
            &[
                ("l_taken_push_1s", 150000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.07),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.06),
            ],
            &[
                ("l_taken_push_1s", 150000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.06),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.05),
            ],
            &[
                ("l_taken_push_1s", 150000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.07),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.05),
            ],
        ],
        bins: &[("b_taken_push", 60000.0)],
        want: 20.985161941,
    },
    Fixed {
        name: "bursts past the cap: the hold",
        cut: true,
        query: &[
            ("q_copies", 8.0),
            ("q_copy_rate", 327680.0),
            ("q_links", 24.0),
            ("q_taken_push_1s", 600000.0),
            ("q_taken_2s", 1200000.0),
            ("q_taken_10s", 6000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.0026),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.0025),
            ],
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.0026),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.0025),
            ],
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.0026),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.0025),
            ],
        ],
        bins: &[("b_taken_push", 60000.0)],
        want: 21.923968512,
    },
    Fixed {
        name: "a lying link of a quarter of the bytes under the hold",
        cut: true,
        query: &[
            ("q_copies", 8.0),
            ("q_copy_rate", 327680.0),
            ("q_links", 24.0),
            ("q_taken_push_1s", 800000.0),
            ("q_taken_2s", 1600000.0),
            ("q_taken_10s", 8000000.0),
        ],
        links: &[
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.028),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.028),
            ],
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.028),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.028),
            ],
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.028),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.028),
            ],
            &[
                ("l_taken_push_1s", 200000.0),
                ("l_unit0_bytes", 33824.0),
                ("l_unit0_read_span", 0.15),
                ("l_unit1_bytes", 33824.0),
                ("l_unit1_read_span", 0.15),
            ],
        ],
        bins: &[("b_taken_push", 80000.0)],
        want: 21.923968512,
    },
];

/// A reading's tokens: the query, the links, then the bins.
fn tokens(r: &Fixed) -> (Vec<f64>, Vec<u32>) {
    let n = 1 + r.links.len() + BINS;
    let mut numeric = vec![0.0; n * NUMERIC_FIELDS];
    let mut set = |token: usize, name: &str, v: f64| {
        let i = token * NUMERIC_FIELDS + numeric_field(name).unwrap();
        numeric[i] = v;
        numeric[i + 1] = lg(v);
    };
    let mut categorical = Vec::with_capacity(n * CATEGORICAL_FIELDS);
    for &(name, v) in r.query {
        set(0, name, v);
    }
    categorical.extend([0, 0, u32::from(r.cut)]);
    for (i, l) in r.links.iter().enumerate() {
        for &(name, v) in *l {
            set(1 + i, name, v);
        }
        categorical.extend([1, 0, 0]);
    }
    for k in 0..BINS {
        let token = 1 + r.links.len() + k;
        set(token, "b_start", -((k + 1) as f64) * 0.1 - 0.003);
        for &(name, v) in r.bins {
            set(token, name, v);
        }
        categorical.extend([2, 0, 0]);
    }
    (numeric, categorical)
}

#[test]
fn committed_weights_load_as_a_meter() {
    let net = Net::from_json(WEIGHTS).unwrap();
    let weights = net.weight_count();
    let flops = net.flops(MAX_TOKENS);
    println!("weights {weights}, flops at {MAX_TOKENS} tokens {flops}");
    assert!(weights <= MAX_WEIGHTS, "{weights} weights");
    assert!(flops <= MAX_FLOPS_PER_READING, "{flops} FLOPs");
    assert!(net.d() <= 64, "d {}", net.d());
    assert!(net.layers().len() <= 4, "{} layers", net.layers().len());
    for l in net.layers() {
        assert!(l.heads.len() <= 4, "{} heads", l.heads.len());
    }
    LoopedMeter::new(WEIGHTS, &[true; 8]).unwrap();
}

#[test]
fn committed_weights_read_fixed_readings_as_the_algorithm() {
    let net = Net::from_json(WEIGHTS).unwrap();
    let mut runner = Runner::new();
    for r in FIXED {
        let (numeric, categorical) = tokens(r);
        let run = runner
            .run(
                &net,
                Tokens {
                    n: categorical.len() / CATEGORICAL_FIELDS,
                    numeric: &numeric,
                    categorical: &categorical,
                },
            )
            .unwrap();
        let got = run.out[0];
        println!("{}: {got:.4}, the algorithm {:.4}", r.name, r.want);
        assert!(
            (got - r.want).abs() < TOLERANCE,
            "{}: {got} against {}",
            r.name,
            r.want
        );
    }
}

#[test]
fn the_uplink_program_reads_fixed_readings_as_the_algorithm() {
    let net = Net::from_json(WEIGHTS).unwrap();
    let mut runner = Runner::new();
    let mut inputs = Inputs::default();
    for r in FIXED {
        let (numeric, categorical) = tokens(r);
        let tokens = || Tokens {
            n: categorical.len() / CATEGORICAL_FIELDS,
            numeric: &numeric,
            categorical: &categorical,
        };
        inputs.set(&tokens());
        let got = read(&inputs);
        assert!(
            (got - r.want).abs() < 1e-6,
            "{}: {got} against {}",
            r.name,
            r.want
        );
        let read = runner.run(&net, tokens()).unwrap().out[0];
        assert!(
            (got - read).abs() < TOLERANCE,
            "{}: {got} against the net's {read}",
            r.name
        );
    }
}
