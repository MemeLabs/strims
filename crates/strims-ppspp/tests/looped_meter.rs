// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The looped meter's tokens and its net's checks.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Once;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use strims_base::time::{Duration, Time};
use strims_looped::{Embedding, Layer, Loops, Mask, Matrix, Net, Readout, Tokens, log2};
use strims_ppspp::looped_meter::{
    BINS, CATEGORICAL, CATEGORICAL_FIELDS, LINK_TOKENS, LoopedMeter, LoopedMeterError,
    MAX_FLOPS_PER_READING, MAX_TOKENS, NUMERIC_FIELDS, PERIOD, SCHEMA_ID, Schedule, Tokenizer,
    check, lg, numeric_field, schema,
};
use strims_ppspp::meter_obs::{Class, Ctx, Obs, Report, Role, UnitReport};
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use tracking_allocator::{
    AllocationGroupId, AllocationGroupToken, AllocationRegistry, AllocationTracker, Allocator,
};

#[global_allocator]
static ALLOC: Allocator<std::alloc::System> = Allocator::system();

/// The allocation group [`Counter`] counts, and its count.
static COUNTED: AtomicUsize = AtomicUsize::new(0);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// Counts the allocations (a reallocation among them) made in the group
/// [`COUNTED`] names: those of the thread that entered it, while it is
/// entered, so other tests' threads don't count.
struct Counter;

impl AllocationTracker for Counter {
    fn allocated(&self, _addr: usize, _size: usize, _wrapped: usize, group: AllocationGroupId) {
        if group.as_usize().get() == COUNTED.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn deallocated(
        &self,
        _addr: usize,
        _size: usize,
        _wrapped: usize,
        _source: AllocationGroupId,
        _current: AllocationGroupId,
    ) {
    }
}

/// The allocations `f` makes on this thread.
fn allocations(f: impl FnOnce()) -> u64 {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        AllocationRegistry::set_global_tracker(Counter).unwrap();
        AllocationRegistry::enable_tracking();
    });
    let mut token = AllocationGroupToken::register().unwrap();
    COUNTED.store(token.id().as_usize().get(), Ordering::Relaxed);
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let guard = token.enter();
    f();
    drop(guard);
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

/// A time on the 10 ms grid, `ms` past an origin.
fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

fn ctx() -> Ctx {
    Ctx {
        role: Role::Seed,
        cut: false,
        copies: 3,
        copy_rate: 50_000.0,
        alloc: ALLOC_UTILIZATION,
        elapsed: Duration::from_secs(12),
    }
}

/// Token `i`'s numeric field `name`.
fn field(tokens: &Tokens<'_>, i: usize, name: &str) -> f64 {
    let f = numeric_field(name).unwrap_or_else(|| panic!("no field {name}"));
    tokens.numeric[i * NUMERIC_FIELDS + f]
}

fn kind(tokens: &Tokens<'_>, i: usize) -> u32 {
    tokens.categorical[i * CATEGORICAL_FIELDS]
}

/// An owned copy of a reading's tokens.
fn owned(tokens: &Tokens<'_>) -> (usize, Vec<u64>, Vec<u32>) {
    (
        tokens.n,
        tokens.numeric.iter().map(|x| x.to_bits()).collect(),
        tokens.categorical.to_vec(),
    )
}

fn taken(link: usize, bytes: u64, class: Class, unit: Option<u32>) -> Obs<'static> {
    Obs::Taken {
        link,
        bytes,
        class,
        unit,
    }
}

fn unsent(link: usize, bytes: u64) -> Obs<'static> {
    Obs::Unsent { link, bytes }
}

fn presence(link: usize, present: bool) -> Obs<'static> {
    Obs::Present { link, present }
}

/// The unsent fields of bin `k` of a reading with `links` link tokens: the
/// sum, the most and the links with any.
fn bin_unsent(tokens: &Tokens<'_>, links: usize, k: usize) -> [f64; 3] {
    ["b_unsent_sum", "b_unsent_max", "b_unsent_links"]
        .map(|name| field(tokens, 1 + links + k, name))
}

/// A few seconds of traffic on `links` links: pushes, control, probes and
/// echoes, unsent samples and a report.
fn traffic(tk: &mut Tokenizer, links: usize, until_ms: i64) {
    let report = Report {
        units: vec![UnitReport {
            unit: 7,
            first_us: 5_000_000,
            last_us: 5_040_000,
            bytes: 9_000,
            frames: vec![(5_020_000, 4_500), (5_040_000, 4_500)],
        }],
        bytes: 12_000,
        from_us: 4_700_000,
        to_us: 5_200_000,
    };
    let mut ms = 0;
    while ms < until_ms {
        for l in 0..links {
            // Within the step, in time order.
            let now = t(ms) + Duration::from_micros(100 * (l as i64 + 1));
            let unit = Some((ms / 200) as u32);
            if ms % 200 == 40 {
                let nonce = (ms - 40) as u32;
                tk.observe(now, &Obs::Echo { link: l, nonce });
            }
            tk.observe(
                now,
                &Obs::Queued {
                    link: l,
                    bytes: 1_200,
                    class: Class::Push,
                    unit,
                },
            );
            tk.observe(now, &taken(l, 1_200 * (l as u64 + 1), Class::Push, unit));
            tk.observe(now, &taken(l, 80, Class::Control, None));
            tk.observe(
                now,
                &Obs::Wrote {
                    link: l,
                    bytes: 1_280,
                    began: now,
                },
            );
            tk.observe(
                now,
                &Obs::Unsent {
                    link: l,
                    bytes: (ms % 300) as u64 * 10,
                },
            );
            if ms % 200 == 0 {
                tk.observe(
                    now,
                    &Obs::Probe {
                        link: l,
                        nonce: ms as u32,
                    },
                );
            }
            if ms == 5_000 {
                tk.observe(
                    now,
                    &Obs::Report {
                        link: l,
                        report: &report,
                    },
                );
            }
        }
        ms += 10;
    }
}

#[test]
fn the_same_observations_give_the_same_tokens() {
    let run = || {
        let mut tk = Tokenizer::new(&[true; 5]);
        traffic(&mut tk, 5, 6_000);
        let a = owned(&tk.tokens(t(6_000), &ctx()));
        let b = owned(&tk.tokens(t(6_100), &ctx()));
        (a, b)
    };
    let first = run();
    assert_eq!(first, run());
    assert_eq!(first.0.0, 1 + 5 + BINS);
}

#[test]
fn a_reading_with_no_history_has_the_query_its_links_and_empty_bins() {
    let mut tk = Tokenizer::new(&[true, false, true]);
    let tokens = tk.tokens(t(0), &ctx());
    assert_eq!(tokens.n, 1 + 2 + BINS);
    assert_eq!(tokens.numeric.len(), tokens.n * NUMERIC_FIELDS);
    assert_eq!(tokens.categorical.len(), tokens.n * CATEGORICAL_FIELDS);
    assert_eq!(&tokens.categorical[..3], &[0, 0, 0]);
    assert_eq!(field(&tokens, 0, "q_copies"), 3.0);
    assert_eq!(field(&tokens, 0, "q_copy_rate"), 50_000.0);
    assert_eq!(field(&tokens, 0, "q_elapsed"), 12.0);
    assert_eq!(field(&tokens, 0, "q_links"), 2.0);
    assert_eq!(field(&tokens, 0, "q_links_lg"), log2(3.0));
    assert_eq!(field(&tokens, 0, "q_taken_10s"), 0.0);
    assert_eq!(kind(&tokens, 1), 1);
    assert_eq!(kind(&tokens, 2), 1);
    for k in 0..BINS {
        let i = 3 + k;
        assert_eq!(kind(&tokens, i), 2);
        let start = field(&tokens, i, "b_start");
        assert!((start + 0.1 * (k as f64 + 1.0)).abs() < 1e-9, "{k} {start}");
        assert_eq!(field(&tokens, i, "b_taken_push"), 0.0);
        // A field of another kind is 0.
        assert_eq!(field(&tokens, i, "q_copies"), 0.0);
    }
    // The links' fields stay 0 on the query, and the query's on the links.
    assert_eq!(field(&tokens, 0, "l_rtt"), 0.0);
    assert_eq!(field(&tokens, 1, "q_copies"), 0.0);
    // The role and cut ride the query alone.
    let relay = Ctx {
        role: Role::Relay,
        cut: true,
        ..ctx()
    };
    let tokens = tk.tokens(t(0), &relay);
    assert_eq!(&tokens.categorical[..3], &[0, 1, 1]);
    assert_eq!(&tokens.categorical[3..6], &[1, 0, 0]);
}

#[test]
fn every_numeric_field_comes_with_its_lg() {
    let mut tk = Tokenizer::new(&[true; 3]);
    traffic(&mut tk, 3, 3_000);
    let tokens = tk.tokens(t(3_000), &ctx());
    let (rows, rest) = tokens.numeric.as_chunks::<NUMERIC_FIELDS>();
    assert!(rest.is_empty());
    for row in rows {
        for [v, lg_v] in row.as_chunks::<2>().0 {
            assert_eq!(lg_v.to_bits(), lg(*v).to_bits(), "{v} {lg_v}");
        }
    }
    assert_eq!(lg(0.0), 0.0);
    assert_eq!(lg(3.0), 2.0);
    assert_eq!(lg(-3.0), -2.0);
}

#[test]
fn more_links_than_its_cap_keep_the_busiest() {
    let links = 30;
    let mut tk = Tokenizer::new(&vec![true; links]);
    traffic(&mut tk, links, 2_000);
    let tokens = tk.tokens(t(2_000), &ctx());
    assert_eq!(tokens.n, MAX_TOKENS);
    assert_eq!(tokens.n, 1 + LINK_TOKENS + BINS);
    assert_eq!(field(&tokens, 0, "q_links"), links as f64);
    // Link l takes 1200·(l+1) bytes a push: the busiest come first.
    let pushes: Vec<f64> = (1..=LINK_TOKENS)
        .map(|i| field(&tokens, i, "l_taken_push_1s"))
        .collect();
    assert!(pushes.windows(2).all(|w| w[0] > w[1]), "{pushes:?}");
    assert_eq!(pushes[0], 100.0 * 1_200.0 * links as f64);
    assert_eq!(pushes[LINK_TOKENS - 1], 100.0 * 1_200.0 * 7.0);
}

#[test]
fn equal_links_rank_by_index() {
    let mut tk = Tokenizer::new(&[true; 4]);
    for l in [3, 1, 2, 0] {
        tk.observe(t(10), &taken(l, 500, Class::Push, Some(1)));
    }
    tk.observe(t(10), &Obs::Unsent { link: 2, bytes: 9 });
    let tokens = tk.tokens(t(100), &ctx());
    let unsent: Vec<f64> = (1..=4).map(|i| field(&tokens, i, "l_unsent")).collect();
    assert_eq!(unsent, [0.0, 0.0, 9.0, 0.0]);
}

#[test]
fn a_link_that_leaves_loses_its_token() {
    let mut tk = Tokenizer::new(&[true; 3]);
    traffic(&mut tk, 3, 1_000);
    assert_eq!(tk.tokens(t(1_000), &ctx()).n, 1 + 3 + BINS);
    tk.observe(
        t(1_000),
        &Obs::Present {
            link: 2,
            present: false,
        },
    );
    let tokens = tk.tokens(t(1_100), &ctx());
    assert_eq!(tokens.n, 1 + 2 + BINS);
    assert_eq!(field(&tokens, 0, "q_links"), 2.0);
    // Its traffic still counts in the node's windows.
    assert_eq!(field(&tokens, 0, "q_taken_push_2s"), 100.0 * 1_200.0 * 6.0);
    tk.observe(
        t(1_100),
        &Obs::Present {
            link: 2,
            present: true,
        },
    );
    assert_eq!(tk.tokens(t(1_200), &ctx()).n, 1 + 3 + BINS);
    // A link it wasn't built with is ignored.
    tk.observe(t(1_200), &taken(9, 1_000_000, Class::Push, None));
    let tokens = tk.tokens(t(1_300), &ctx());
    assert_eq!(field(&tokens, 0, "q_taken_push_200ms"), 0.0);
}

#[test]
fn a_link_that_leaves_forgets_its_report_and_units_and_keeps_its_path() {
    let mut tk = Tokenizer::new(&[true]);
    for ms in [1_000, 1_010, 1_050] {
        tk.observe(t(ms), &taken(0, 1_000, Class::Push, Some(4)));
    }
    tk.observe(t(1_000), &Obs::Probe { link: 0, nonce: 1 });
    tk.observe(t(1_030), &Obs::Echo { link: 0, nonce: 1 });
    let report = Report {
        units: vec![UnitReport {
            unit: 4,
            first_us: 0,
            last_us: 80_000,
            bytes: 3_000,
            frames: vec![(80_000, 1_000); 3],
        }],
        bytes: 5_000,
        from_us: 0,
        to_us: 1_000_000,
    };
    let r = Obs::Report {
        link: 0,
        report: &report,
    };
    tk.observe(t(1_300), &r);
    let tokens = tk.tokens(t(1_400), &ctx());
    assert_eq!(field(&tokens, 1, "l_report_bytes"), 5_000.0);
    assert_eq!(field(&tokens, 1, "l_unit0_frames"), 3.0);
    assert!((field(&tokens, 1, "l_unit0_taken_span") - 0.05).abs() < 1e-12);
    let presence = |present| Obs::Present { link: 0, present };
    tk.observe(t(1_500), &presence(false));
    tk.observe(t(1_600), &presence(true));
    let tokens = tk.tokens(t(1_700), &ctx());
    for name in [
        "l_report_bytes",
        "l_report_span",
        "l_unit0_frames",
        "l_unit0_bytes",
        "l_unit0_read_span",
        "l_unit0_taken_span",
        "l_unit1_frames",
    ] {
        assert_eq!(field(&tokens, 1, name), 0.0, "{name}");
    }
    // Its path reading stays, dated by its echo's age.
    assert!((field(&tokens, 1, "l_rtt") - 0.03).abs() < 1e-12);
    assert!((field(&tokens, 1, "l_echo_age") - 0.67).abs() < 1e-12);
    // The old session's unit has no taken span in the new one.
    tk.observe(t(1_700), &r);
    let tokens = tk.tokens(t(1_800), &ctx());
    assert_eq!(field(&tokens, 1, "l_unit0_frames"), 3.0);
    assert_eq!(field(&tokens, 1, "l_unit0_taken_span"), 0.0);
    // A presence it already has changes nothing.
    tk.observe(t(1_800), &presence(true));
    assert_eq!(
        field(&tk.tokens(t(1_900), &ctx()), 1, "l_unit0_frames"),
        3.0
    );
}

#[test]
fn a_link_that_leaves_clears_its_unsent_level() {
    let mut tk = Tokenizer::new(&[true, true]);
    tk.observe(t(1_000), &unsent(0, 12_000));
    tk.observe(t(1_000), &unsent(1, 4_000));
    // No sample of 0 follows.
    tk.observe(t(1_050), &presence(0, false));
    let tokens = tk.tokens(t(1_100), &ctx());
    assert_eq!(field(&tokens, 0, "q_unsent"), 4_000.0);
    assert_eq!(bin_unsent(&tokens, 1, 0), [4_000.0, 4_000.0, 1.0]);
    // The other link's drain leaves none.
    tk.observe(t(1_150), &unsent(1, 0));
    let tokens = tk.tokens(t(1_200), &ctx());
    assert_eq!(field(&tokens, 0, "q_unsent"), 0.0);
    assert_eq!(bin_unsent(&tokens, 1, 0), [0.0; 3]);
    // It rejoins with none.
    tk.observe(t(1_250), &presence(0, true));
    let tokens = tk.tokens(t(1_300), &ctx());
    assert_eq!(field(&tokens, 1, "l_unsent"), 0.0);
}

#[test]
fn a_departure_in_a_bins_last_step_lowers_the_bin() {
    let mut tk = Tokenizer::new(&[true, true]);
    tk.observe(t(1_000), &unsent(0, 12_000));
    tk.observe(t(1_000), &unsent(1, 4_000));
    // In [1090, 1100), the last step of the reading's bin 0.
    tk.observe(t(1_096), &presence(0, false));
    let tokens = tk.tokens(t(1_100), &ctx());
    assert_eq!(bin_unsent(&tokens, 1, 0), [4_000.0, 4_000.0, 1.0]);
    // The step before it keeps its level: bin 1 of this reading ends there.
    let tokens = tk.tokens(t(1_190), &ctx());
    assert_eq!(bin_unsent(&tokens, 1, 1), [16_000.0, 12_000.0, 2.0]);
}

#[test]
fn a_sample_after_a_departure_is_the_links_level_until_its_presence_changes() {
    let mut tk = Tokenizer::new(&[true, true]);
    tk.observe(t(1_000), &unsent(0, 12_000));
    tk.observe(t(1_050), &presence(0, false));
    tk.observe(t(1_060), &unsent(0, 9_000));
    let tokens = tk.tokens(t(1_100), &ctx());
    assert_eq!(field(&tokens, 0, "q_links"), 1.0);
    assert_eq!(field(&tokens, 0, "q_unsent"), 9_000.0);
    assert_eq!(bin_unsent(&tokens, 1, 0), [9_000.0, 9_000.0, 1.0]);
    // A presence it already has changes nothing.
    tk.observe(t(1_150), &presence(0, false));
    let tokens = tk.tokens(t(5_000), &ctx());
    assert_eq!(field(&tokens, 0, "q_unsent"), 9_000.0);
    assert_eq!(bin_unsent(&tokens, 1, 0), [9_000.0, 9_000.0, 1.0]);
    // Its join clears it, in [5090, 5100), the last step of bin 0.
    tk.observe(t(5_096), &presence(0, true));
    let tokens = tk.tokens(t(5_100), &ctx());
    assert_eq!(field(&tokens, 0, "q_links"), 2.0);
    assert_eq!(field(&tokens, 0, "q_unsent"), 0.0);
    assert_eq!(field(&tokens, 1, "l_unsent"), 0.0);
    assert_eq!(field(&tokens, 2, "l_unsent"), 0.0);
    assert_eq!(bin_unsent(&tokens, 2, 0), [0.0; 3]);
}

#[test]
fn a_links_most_unsent_bytes_span_its_rejoin() {
    let mut tk = Tokenizer::new(&[true]);
    tk.observe(t(1_000), &unsent(0, 12_000));
    tk.observe(t(1_055), &presence(0, false));
    tk.observe(t(1_250), &presence(0, true));
    tk.observe(t(1_260), &unsent(0, 700));
    let tokens = tk.tokens(t(1_300), &ctx());
    assert_eq!(field(&tokens, 0, "q_unsent"), 700.0);
    assert_eq!(field(&tokens, 1, "l_unsent"), 700.0);
    assert_eq!(field(&tokens, 1, "l_unsent_max_1s"), 12_000.0);
    // The bins' ends, 1.3, 1.2 and 1.1 s.
    assert_eq!(bin_unsent(&tokens, 1, 0), [700.0, 700.0, 1.0]);
    assert_eq!(bin_unsent(&tokens, 1, 1), [0.0; 3]);
    assert_eq!(bin_unsent(&tokens, 1, 2), [0.0; 3]);
    // The departure's step, [1050, 1060), opened at the old level; it leaves
    // the 1 s after 2.05 s.
    let tokens = tk.tokens(t(2_050), &ctx());
    assert_eq!(field(&tokens, 1, "l_unsent_max_1s"), 12_000.0);
    let tokens = tk.tokens(t(2_060), &ctx());
    assert_eq!(field(&tokens, 1, "l_unsent_max_1s"), 700.0);
}

#[test]
fn windows_and_bins_sum_their_steps() {
    let mut tk = Tokenizer::new(&[true]);
    // At now = 10 s: 11 s, 5 s, 1.5 s, 0.3 s, 0.2 s and 0.05 s ago.
    for (ago, bytes) in [
        (11_000, 100_000),
        (5_000, 10_000),
        (1_500, 1_000),
        (300, 100),
        (200, 10),
        (50, 1),
    ] {
        let at = 10_000 - ago;
        if at >= 0 {
            tk.observe(t(at), &taken(0, bytes, Class::Answer, Some(1)));
            tk.observe(
                t(at),
                &Obs::Wrote {
                    link: 0,
                    bytes,
                    began: t(at),
                },
            );
        }
    }
    let tokens = tk.tokens(t(10_000), &ctx());
    assert_eq!(field(&tokens, 0, "q_taken_answer_200ms"), 11.0);
    assert_eq!(field(&tokens, 0, "q_taken_answer_1s"), 111.0);
    assert_eq!(field(&tokens, 0, "q_taken_answer_2s"), 1_111.0);
    assert_eq!(field(&tokens, 0, "q_taken_answer_10s"), 11_111.0);
    assert_eq!(field(&tokens, 0, "q_taken_10s"), 11_111.0);
    assert_eq!(field(&tokens, 0, "q_taken_push_10s"), 0.0);
    assert_eq!(field(&tokens, 0, "q_wrote_1s"), 111.0);
    assert_eq!(field(&tokens, 1, "l_taken_answer_200ms"), 11.0);
    assert_eq!(field(&tokens, 1, "l_taken_answer_1s"), 111.0);
    // An observation earlier than the one before it counts at that one's
    // step.
    let mut late = Tokenizer::new(&[true]);
    late.observe(t(9_950), &taken(0, 1, Class::Answer, Some(1)));
    late.observe(t(8_500), &taken(0, 1_000, Class::Answer, Some(1)));
    let late = late.tokens(t(10_000), &ctx());
    assert_eq!(field(&late, 0, "q_taken_answer_200ms"), 1_001.0);
    // Bin k covers [now − (k+1)·100 ms, now − k·100 ms): 0.2 s ago is bin
    // 1's start, 0.3 s ago bin 2's, 1.5 s ago bin 14's.
    let bin = |k: usize| field(&tokens, 2 + k, "b_taken_answer");
    assert_eq!(bin(0), 1.0);
    assert_eq!(bin(1), 10.0);
    assert_eq!(bin(2), 100.0);
    assert_eq!(bin(3), 0.0);
    assert_eq!(bin(14), 1_000.0);
    let all: f64 = (0..BINS).map(bin).sum();
    assert_eq!(all, 1_111.0);
}

#[test]
fn an_observation_at_a_readings_instant_counts_in_the_next_reading() {
    for before in [true, false] {
        let mut tk = Tokenizer::new(&[true]);
        let o = taken(0, 7, Class::Push, Some(1));
        if before {
            tk.observe(t(1_000), &o);
        }
        let at = field(&tk.tokens(t(1_000), &ctx()), 0, "q_taken_push_1s");
        if !before {
            tk.observe(t(1_000), &o);
        }
        let next = field(&tk.tokens(t(2_000), &ctx()), 0, "q_taken_push_1s");
        let after = field(&tk.tokens(t(2_010), &ctx()), 0, "q_taken_push_1s");
        assert_eq!((at, next, after), (0.0, 7.0, 0.0), "{before}");
    }
}

#[test]
fn unsent_levels_hold_until_their_next_sample() {
    let mut tk = Tokenizer::new(&[true, true]);
    tk.observe(
        t(100),
        &Obs::Unsent {
            link: 0,
            bytes: 500,
        },
    );
    tk.observe(
        t(1_450),
        &Obs::Unsent {
            link: 0,
            bytes: 9_000,
        },
    );
    tk.observe(
        t(1_460),
        &Obs::Unsent {
            link: 0,
            bytes: 2_000,
        },
    );
    tk.observe(
        t(1_700),
        &Obs::Unsent {
            link: 1,
            bytes: 300,
        },
    );
    let tokens = tk.tokens(t(2_000), &ctx());
    assert_eq!(field(&tokens, 0, "q_unsent"), 2_300.0);
    let link0 = (1..=2)
        .find(|&i| field(&tokens, i, "l_unsent") == 2_000.0)
        .unwrap();
    assert_eq!(field(&tokens, link0, "l_unsent_max_1s"), 9_000.0);
    let end = |k: usize, f: &str| field(&tokens, 3 + k, f);
    // Bin k ends at 2 s − k·100 ms; a sample at a bin's end is the next
    // bin's.
    assert_eq!(end(0, "b_unsent_sum"), 2_300.0);
    assert_eq!(end(0, "b_unsent_max"), 2_000.0);
    assert_eq!(end(0, "b_unsent_links"), 2.0);
    assert_eq!(end(2, "b_unsent_sum"), 2_300.0);
    assert_eq!(end(3, "b_unsent_sum"), 2_000.0);
    assert_eq!(end(3, "b_unsent_links"), 1.0);
    assert_eq!(end(5, "b_unsent_sum"), 2_000.0);
    assert_eq!(end(6, "b_unsent_sum"), 500.0);
    assert_eq!(end(6, "b_unsent_max"), 500.0);
    assert_eq!(end(18, "b_unsent_sum"), 500.0);
    assert_eq!(end(19, "b_unsent_sum"), 0.0);
    // A second later the 9000 has left the link's 1 s.
    let tokens = tk.tokens(t(3_000), &ctx());
    let link0 = (1..=2)
        .find(|&i| field(&tokens, i, "l_unsent") == 2_000.0)
        .unwrap();
    assert_eq!(field(&tokens, link0, "l_unsent_max_1s"), 2_000.0);
    // A level sampled at a reading's instant is the link's now, and its
    // most over the last 1 s takes it in.
    tk.observe(
        t(3_000),
        &Obs::Unsent {
            link: 1,
            bytes: 50_000,
        },
    );
    let tokens = tk.tokens(t(3_000), &ctx());
    let link1 = (1..=2)
        .find(|&i| field(&tokens, i, "l_unsent") == 50_000.0)
        .unwrap();
    assert_eq!(field(&tokens, link1, "l_unsent_max_1s"), 50_000.0);
}

#[test]
fn reports_give_their_last_two_units_and_the_links_own_spans() {
    let mut tk = Tokenizer::new(&[true]);
    for (ms, unit) in [(1_000, 4), (1_010, 4), (1_050, 4), (1_200, 5), (1_230, 5)] {
        tk.observe(t(ms), &taken(0, 1_000, Class::Push, Some(unit)));
    }
    tk.observe(t(1_100), &taken(0, 64, Class::Pad, Some(4)));
    let unit = |unit, first_us, last_us, frames| UnitReport {
        unit,
        first_us,
        last_us,
        bytes: 3_000,
        frames: vec![(last_us, 1_000); frames],
    };
    let first = Report {
        units: vec![unit(3, 0, 10, 1), unit(4, 900_000, 980_000, 3)],
        bytes: 5_000,
        from_us: 0,
        to_us: 1_000_000,
    };
    tk.observe(
        t(1_300),
        &Obs::Report {
            link: 0,
            report: &first,
        },
    );
    let tokens = tk.tokens(t(1_400), &ctx());
    assert_eq!(field(&tokens, 1, "l_report_bytes"), 5_000.0);
    assert_eq!(field(&tokens, 1, "l_report_span"), 1.0);
    assert_eq!(field(&tokens, 1, "l_unit0_frames"), 3.0);
    assert_eq!(field(&tokens, 1, "l_unit0_bytes"), 3_000.0);
    assert!((field(&tokens, 1, "l_unit0_read_span") - 0.08).abs() < 1e-12);
    // Unit 4's push frames went from 1.00 s to 1.05 s; the pad isn't one.
    assert!((field(&tokens, 1, "l_unit0_taken_span") - 0.05).abs() < 1e-12);
    assert_eq!(field(&tokens, 1, "l_unit1_frames"), 1.0);
    assert_eq!(field(&tokens, 1, "l_unit1_taken_span"), 0.0);
    // A later report moves the units on; a lying span stays finite.
    let second = Report {
        units: vec![unit(5, 2_000_000, 1_000_000, 2)],
        bytes: 1,
        from_us: 1_000_000,
        to_us: 0,
    };
    tk.observe(
        t(1_500),
        &Obs::Report {
            link: 0,
            report: &second,
        },
    );
    let tokens = tk.tokens(t(1_600), &ctx());
    assert_eq!(field(&tokens, 1, "l_report_span"), -1.0);
    assert_eq!(field(&tokens, 1, "l_report_span_lg"), -1.0);
    assert_eq!(field(&tokens, 1, "l_unit0_read_span"), -1.0);
    assert!((field(&tokens, 1, "l_unit0_taken_span") - 0.03).abs() < 1e-12);
    assert_eq!(field(&tokens, 1, "l_unit1_frames"), 3.0);
}

#[test]
fn the_path_fields_follow_the_links_probes() {
    let mut tk = Tokenizer::new(&[true]);
    for i in 0..10 {
        let at = 200 * i;
        tk.observe(t(at), &taken(0, 10_000, Class::Push, Some(i as u32)));
        tk.observe(
            t(at),
            &Obs::Probe {
                link: 0,
                nonce: i as u32,
            },
        );
        tk.observe(
            t(at + 30),
            &Obs::Echo {
                link: 0,
                nonce: i as u32,
            },
        );
    }
    let tokens = tk.tokens(t(2_000), &ctx());
    assert!((field(&tokens, 1, "l_rtt") - 0.03).abs() < 1e-12);
    assert!((field(&tokens, 1, "l_base") - 0.03).abs() < 1e-12);
    assert!((field(&tokens, 1, "l_recent_min") - 0.03).abs() < 1e-12);
    assert!(field(&tokens, 1, "l_rate") > 0.0);
    assert!((field(&tokens, 1, "l_echo_age") - 0.17).abs() < 1e-12);
    let probes: f64 = (0..BINS).map(|k| field(&tokens, 2 + k, "b_probes")).sum();
    let echoes: f64 = (0..BINS).map(|k| field(&tokens, 2 + k, "b_echoes")).sum();
    assert_eq!((probes, echoes), (10.0, 10.0));
}

#[test]
fn the_schema_names_every_field_in_order() {
    let s = schema();
    assert_eq!(SCHEMA_ID, "strims-looped-meter/2");
    assert!(s.starts_with(&format!(r#"{{"id":"{SCHEMA_ID}","period_ms":200,"#)));
    assert!(s.contains(r#""max_flops":20000000,"max_tokens":45,"#));
    let numeric = s.split(r#""numeric":["#).nth(1).unwrap();
    let names: Vec<&str> = numeric
        .split(']')
        .next()
        .unwrap()
        .split(',')
        .map(|n| n.trim_matches('"'))
        .collect();
    assert_eq!(names.len(), NUMERIC_FIELDS);
    for (i, name) in names.iter().enumerate() {
        assert_eq!(numeric_field(name), Some(i), "{name}");
    }
    assert_eq!(names[0], "q_copies");
    assert_eq!(names[1], "q_copies_lg");
    assert_eq!(numeric_field("nothing"), None);
    for (name, values) in CATEGORICAL {
        let quoted: Vec<String> = values.iter().map(|v| format!("\"{v}\"")).collect();
        assert!(
            s.contains(&format!(
                r#"{{"name":"{name}","values":[{}]}}"#,
                quoted.join(",")
            )),
            "{name}"
        );
    }
}

#[test]
fn a_schedule_runs_at_every_second_100_ms_reading() {
    let mut s = Schedule::default();
    let due: Vec<i64> = (0..20)
        .map(|i| i * 100)
        .filter(|&ms| s.due(t(ms)))
        .collect();
    assert_eq!(due, (0..10).map(|i| i * 200).collect::<Vec<_>>());
    // A gap of a period or more starts the next period at the reading.
    assert!(s.due(t(5_050)));
    assert!(!s.due(t(5_200)));
    assert!(s.due(t(5_250)));
    assert_eq!(PERIOD, Duration::from_millis(200));
}

/// The bench's pushes are taken at its 100 ms readings' instants, and the
/// 200 ms windows of the runs at every second reading tile them: each
/// lands in one run's window.
#[test]
fn runs_at_every_second_reading_count_each_reading_instants_bytes_once() {
    let mut tk = Tokenizer::new(&[true]);
    let mut s = Schedule::default();
    let mut counted = 0.0;
    for i in 0..30 {
        let now = t(i * 100);
        // Before the reading and after it, at its instant.
        tk.observe(now, &taken(0, 1, Class::Push, Some(1)));
        if s.due(now) {
            counted += field(&tk.tokens(now, &ctx()), 0, "q_taken_push_200ms");
        }
        tk.observe(now, &taken(0, 10, Class::Push, Some(1)));
    }
    let now = t(3_000);
    assert!(s.due(now));
    counted += field(&tk.tokens(now, &ctx()), 0, "q_taken_push_200ms");
    assert_eq!(counted, 30.0 * 11.0);
}

/// A net of d = 4 over the schema: one zero layer, and a readout of
/// lg(bytes taken over the last 1 s) and, past it, the raw fields
/// `extra` names.
fn reading_net(extra: &[&str]) -> Net {
    let d = 4;
    let mut numeric = Matrix::zeros(NUMERIC_FIELDS, d);
    let mut set = |name: &str, dim: usize| {
        let f = numeric_field(name).unwrap();
        numeric.data[f * d + dim] = 1.0;
    };
    set("q_taken_1s_lg", 0);
    for (i, name) in extra.iter().enumerate() {
        set(name, 1 + i);
    }
    let tables: Vec<usize> = CATEGORICAL.iter().map(|(_, v)| v.len()).collect();
    let out = 1 + extra.len();
    Net::new(
        d,
        Embedding {
            numeric,
            ..Embedding::zeros(d, NUMERIC_FIELDS, &tables)
        },
        vec![Layer::zeros(d, 1, 1, 1, Mask::None)],
        Loops::fixed(1),
        Readout {
            w: Matrix::from_fn(out, d, |r, c| f64::from(u8::from(r == c))),
            b: vec![0.0; out],
        },
    )
    .unwrap()
    .with_meta("schema", SCHEMA_ID)
}

#[test]
fn a_net_that_reads_its_writes_reads_the_rate_they_wrote() {
    let mut m = LoopedMeter::with_net(reading_net(&["q_copies"]), &[true; 2]).unwrap();
    assert!(m.outputs().is_empty());
    for ms in (0..3_000).step_by(10) {
        m.observe(t(ms), &taken(ms as usize % 2, 1_000, Class::Push, Some(1)));
        m.observe(t(ms), &taken(0, 50, Class::Pad, None));
    }
    let close = |r: Option<f64>, v: f64| r.is_some_and(|r| (r / v - 1.0).abs() < 1e-12);
    // 100 pushes of 1000 bytes in [2 s, 3 s), 2^lg(v) = v + 1; padding
    // isn't counted.
    let r = m.reading(t(3_000), &ctx());
    assert!(close(r, 100_001.0), "{r:?}");
    assert_eq!(m.outputs().len(), 2);
    assert_eq!(m.outputs()[1], 3.0);
    // Between runs the reading is cached.
    m.observe(t(3_050), &taken(0, 1_000_000, Class::Push, Some(2)));
    assert_eq!(m.reading(t(3_100), &ctx()), r);
    let r = m.reading(t(3_200), &ctx());
    assert!(close(r, 1_080_001.0), "{r:?}");
}

/// Feeds `o` at `now` to the meter and the tokenizer.
fn feed(m: &mut LoopedMeter, tk: &mut Tokenizer, now: Time, o: &Obs<'_>) {
    m.observe(now, o);
    tk.observe(now, o);
}

#[test]
fn a_reading_allocates_nothing() {
    let links = 30;
    let mut m = LoopedMeter::with_net(reading_net(&["q_copies", "q_links"]), &[true; 30]).unwrap();
    let mut tk = Tokenizer::new(&[true; 30]);
    let report = Report {
        units: (0..4)
            .map(|u| UnitReport {
                unit: u,
                first_us: 1_000 * i64::from(u),
                last_us: 1_000 * i64::from(u) + 500,
                bytes: 4_000,
                frames: vec![(0, 1_000); 4],
            })
            .collect(),
        bytes: 16_000,
        from_us: 0,
        to_us: 500_000,
    };
    // The counter counts.
    assert_eq!(allocations(|| drop(std::hint::black_box(vec![0u8; 8]))), 1);
    let made = allocations(|| {
        for ms in (0..3_000).step_by(10) {
            for l in 0..links {
                let now = t(ms) + Duration::from_micros(10 * (l as i64 + 1));
                let unit = Some(ms as u32 / 40);
                let data = [
                    Obs::Queued {
                        link: l,
                        bytes: 1_000,
                        class: Class::Push,
                        unit,
                    },
                    taken(l, 1_000, Class::Push, unit),
                    taken(l, 60, Class::Control, None),
                    Obs::Wrote {
                        link: l,
                        bytes: 1_060,
                        began: now,
                    },
                    Obs::Unsent {
                        link: l,
                        bytes: (ms % 70) as u64,
                    },
                ];
                for o in &data {
                    feed(&mut m, &mut tk, now, o);
                }
                let nonce = (ms / 200) as u32;
                if ms % 200 == 0 {
                    feed(&mut m, &mut tk, now, &Obs::Probe { link: l, nonce });
                }
                if ms % 200 == 50 {
                    feed(&mut m, &mut tk, now, &Obs::Echo { link: l, nonce });
                    let r = Obs::Report {
                        link: l,
                        report: &report,
                    };
                    feed(&mut m, &mut tk, now, &r);
                }
                if l == 3 && (ms == 1_000 || ms == 1_500) {
                    let present = ms == 1_500;
                    feed(&mut m, &mut tk, now, &Obs::Present { link: l, present });
                }
            }
            if ms % 100 == 0 {
                std::hint::black_box(m.reading(t(ms), &ctx()));
                std::hint::black_box(tk.tokens(t(ms), &ctx()).n);
            }
        }
    });
    assert_eq!(made, 0);
}

#[test]
fn a_net_off_the_schema_is_refused() {
    let tables: Vec<usize> = CATEGORICAL.iter().map(|(_, v)| v.len()).collect();
    let bare = |numeric: usize, tables: &[usize]| {
        Net::new(
            2,
            Embedding::zeros(2, numeric, tables),
            Vec::new(),
            Loops::fixed(1),
            Readout {
                w: Matrix::zeros(1, 2),
                b: vec![0.0],
            },
        )
        .unwrap()
    };
    let net =
        |numeric: usize, tables: &[usize]| bare(numeric, tables).with_meta("schema", SCHEMA_ID);
    assert!(check(&net(NUMERIC_FIELDS, &tables)).is_ok());
    // A file for another schema, or for none, is refused whatever its
    // fields.
    let other = net(NUMERIC_FIELDS, &tables).with_meta("schema", "strims-looped-meter/1");
    let err = LoopedMeter::new(&other.to_json(), &[]).unwrap_err();
    assert!(
        matches!(&err, LoopedMeterError::Schema { found: Some(f) } if f == "strims-looped-meter/1"),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        r#"the net's meta.schema is "strims-looped-meter/1", the meter reads "strims-looped-meter/2""#
    );
    let err = LoopedMeter::new(&bare(NUMERIC_FIELDS, &tables).to_json(), &[]).unwrap_err();
    assert!(
        matches!(err, LoopedMeterError::Schema { found: None }),
        "{err}"
    );
    assert!(err.to_string().contains("is missing"), "{err}");
    assert!(matches!(
        check(&net(NUMERIC_FIELDS - 1, &tables)),
        Err(LoopedMeterError::NumericFields { found, .. }) if found == NUMERIC_FIELDS - 1
    ));
    assert!(matches!(
        check(&net(NUMERIC_FIELDS, &tables[..2])),
        Err(LoopedMeterError::CategoricalFields { found: 2, .. })
    ));
    assert!(matches!(
        check(&net(NUMERIC_FIELDS, &[3, 2, 3])),
        Err(LoopedMeterError::Values {
            field: "cut",
            expected: 2,
            found: 3
        })
    ));
    assert!(matches!(
        LoopedMeter::new(&net(NUMERIC_FIELDS, &[4, 2, 2]).to_json(), &[]),
        Err(LoopedMeterError::Values { field: "kind", .. })
    ));
    assert!(matches!(
        LoopedMeter::new("{}", &[]),
        Err(LoopedMeterError::Weights(_))
    ));
}

/// A net of d = `d`, one layer of `heads` × `d_k` heads and `d_hidden`,
/// run `loops` times, over the schema.
fn sized_net(d: usize, heads: usize, d_k: usize, d_hidden: usize, loops: u32) -> Net {
    let tables: Vec<usize> = CATEGORICAL.iter().map(|(_, v)| v.len()).collect();
    Net::new(
        d,
        Embedding::zeros(d, NUMERIC_FIELDS, &tables),
        vec![Layer::zeros(d, heads, d_k, d_hidden, Mask::None)],
        Loops::fixed(loops),
        Readout {
            w: Matrix::zeros(1, d),
            b: vec![0.0],
        },
    )
    .unwrap()
    .with_meta("schema", SCHEMA_ID)
}

#[test]
fn the_reference_net_fits_the_flop_cap_and_a_larger_one_is_refused() {
    let reference = sized_net(32, 4, 8, 64, 8);
    let flops = reference.flops(MAX_TOKENS);
    eprintln!(
        "reference net (d 32, 4x8 heads, hidden 64, R 8): {flops} FLOPs at {MAX_TOKENS} tokens"
    );
    let n = MAX_TOKENS as u64;
    let embed = n * (2 * 32 * NUMERIC_FIELDS as u64 + 32 * CATEGORICAL_FIELDS as u64);
    assert_eq!(flops, embed + 8 * (292 * n * n + 16_640 * n) + 65);
    assert!(flops <= MAX_FLOPS_PER_READING);
    assert!(LoopedMeter::with_net(reference, &[true]).is_ok());
    let large = sized_net(32, 4, 8, 64, 20);
    assert!(matches!(
        LoopedMeter::with_net(large, &[true]),
        Err(LoopedMeterError::Flops {
            tokens: MAX_TOKENS,
            cap: MAX_FLOPS_PER_READING,
            ..
        })
    ));
}

#[test]
fn an_output_reads_its_power_of_two_and_nothing_where_that_isnt_finite() {
    let mut m = LoopedMeter::with_net(reading_net(&[]), &[true]).unwrap();
    m.observe(t(0), &taken(0, u64::MAX, Class::Push, None));
    let big = m.reading(t(100), &ctx()).unwrap();
    assert!((big / u64::MAX as f64 - 1.0).abs() < 1e-12, "{big}");
    // out[0] = a·L + b·L, L = lg(u64::MAX) = 64.
    let tables: Vec<usize> = CATEGORICAL.iter().map(|(_, v)| v.len()).collect();
    let net = |a: f64, b: f64| {
        let mut numeric = Matrix::zeros(NUMERIC_FIELDS, 2);
        let f = numeric_field("q_taken_1s_lg").unwrap();
        numeric.data[2 * f] = a;
        numeric.data[2 * f + 1] = b;
        Net::new(
            2,
            Embedding {
                numeric,
                ..Embedding::zeros(2, NUMERIC_FIELDS, &tables)
            },
            Vec::new(),
            Loops::fixed(0),
            Readout {
                w: Matrix::from_fn(1, 2, |_, _| 1.0),
                b: vec![0.0],
            },
        )
        .unwrap()
        .with_meta("schema", SCHEMA_ID)
    };
    let read = |a: f64, b: f64| {
        let mut m = LoopedMeter::with_net(net(a, b), &[true]).unwrap();
        m.observe(t(0), &taken(0, u64::MAX, Class::Push, None));
        let r = m.reading(t(100), &ctx());
        assert_eq!(m.outputs().len(), 1);
        (m.outputs()[0], r)
    };
    // 2^1280 isn't finite.
    assert_eq!(read(20.0, 0.0), (1_280.0, None));
    // 2^-2560 rounds to 0, and so does 2^-∞.
    assert_eq!(read(-40.0, 0.0), (-2_560.0, Some(0.0)));
    assert_eq!(read(-1e308, 0.0), (f64::NEG_INFINITY, Some(0.0)));
    // ∞ − ∞ is NaN.
    let (out, r) = read(1e308, -1e308);
    assert!(out.is_nan() && r.is_none(), "{out} {r:?}");
}
