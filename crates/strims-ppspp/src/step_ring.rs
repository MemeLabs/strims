// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Windows over the clock's grid: counters kept a row a [`STEP`], step j
//! covering [j·STEP, (j+1)·STEP), over a fixed number of steps ([`Ring`]).

use strims_base::time::{Duration, Time};

/// The grid every window is summed on.
pub const STEP: Duration = Duration::from_millis(10);

pub(crate) const STEP_NS: i64 = STEP.as_nanos();

/// The step that holds `t`: step j covers [j·STEP, (j+1)·STEP).
pub(crate) fn step_of(t: Time) -> i64 {
    t.unix_nanos().div_euclid(STEP_NS)
}

/// Rows of K counters, one a step, over the last `rows.len()` steps: the
/// windows' and the step being filled.
#[derive(Clone, Debug)]
pub(crate) struct Ring<const K: usize> {
    rows: Vec<[u64; K]>,
    /// The newest row's step; `None` before the first.
    head: Option<i64>,
}

impl<const K: usize> Ring<K> {
    pub(crate) fn new(steps: i64) -> Self {
        Ring {
            rows: vec![[0; K]; steps.max(1) as usize],
            head: None,
        }
    }

    fn len(&self) -> i64 {
        self.rows.len() as i64
    }

    fn slot(&self, step: i64) -> usize {
        step.rem_euclid(self.len()) as usize
    }

    /// Opens every row up to `step` as `init`, and returns the newest row's
    /// step: `step`, or the newest's if it is later.
    pub(crate) fn advance(&mut self, step: i64, init: [u64; K]) -> i64 {
        match self.head {
            Some(head) if step <= head => head,
            Some(head) if step - head < self.len() => {
                for s in head + 1..=step {
                    let i = self.slot(s);
                    if let Some(row) = self.rows.get_mut(i) {
                        *row = init;
                    }
                }
                self.head = Some(step);
                step
            }
            _ => {
                self.rows.fill(init);
                self.head = Some(step);
                step
            }
        }
    }

    /// The newest row.
    pub(crate) fn head_mut(&mut self) -> Option<&mut [u64; K]> {
        let i = self.slot(self.head?);
        self.rows.get_mut(i)
    }

    /// The row of `step`, `None` outside the ring.
    pub(crate) fn get(&self, step: i64) -> Option<&[u64; K]> {
        let head = self.head?;
        if step > head || head - step >= self.len() {
            return None;
        }
        self.rows.get(self.slot(step))
    }

    /// Column `col` summed over steps `from..=to`.
    pub(crate) fn sum(&self, col: usize, from: i64, to: i64) -> u64 {
        (from..=to)
            .filter_map(|s| self.get(s)?.get(col).copied())
            .fold(0, u64::saturating_add)
    }

    /// Column `col`'s most over steps `from..=to`.
    pub(crate) fn max(&self, col: usize, from: i64, to: i64) -> u64 {
        (from..=to)
            .filter_map(|s| self.get(s)?.get(col).copied())
            .max()
            .unwrap_or(0)
    }

    /// Forgets every row: each reads nothing until the next
    /// [`Ring::advance`], which opens them all.
    pub(crate) fn clear(&mut self) {
        self.head = None;
    }
}
