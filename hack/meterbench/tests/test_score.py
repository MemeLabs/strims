# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Tests for hack/meterbench/score.py's censored drop/rise median."""

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
METERBENCH = HERE.parent
LOOPED = METERBENCH.parent / "looped-meter"
sys.path.insert(0, str(METERBENCH))
sys.path.insert(0, str(LOOPED))

import dev_run  # noqa: E402
import score  # noqa: E402


class CensoredMedian(unittest.TestCase):
    def test_empty_returns_none_and_dash(self):
        self.assertIsNone(score.med_t([]))
        self.assertEqual(score.fmt_t([]), "     -")

    def test_uncensored_matches_q_half(self):
        xs = [3.0, 0.0, 1.2, 5.4, 2.0]
        self.assertEqual(score.med_t(xs), 2.0)
        self.assertEqual(score.fmt_t(xs), "   2.0")

    def test_censored_below_half_shifts_median_up_not_down(self):
        # Mirrors the real halve-cable trained distribution:
        # 63 censored (>30), 13 zeros, 52 positive times.
        xs = [-30.0] * 63 + [0.0] * 13 + [float(i) for i in range(1, 53)]
        # Index 64 of 128 sorted as [0..0 (13), 1..52 (52), >30 (63)] is 52.0!
        self.assertEqual(score.med_t(xs), 52.0)
        self.assertEqual(score.fmt_t(xs), "  52.0")

    def test_censored_at_or_above_half_is_censored(self):
        # 64 of 128 censored: index int(0.5 * 128) == 64 is the first censored entry.
        xs = [-30.0] * 64 + [0.0] * 64
        self.assertEqual(score.med_t(xs), -30.0)
        self.assertEqual(score.fmt_t(xs), "  > 30")

        # 65 of 128 censored.
        xs2 = [-30.0] * 65 + [0.5] * 63
        self.assertEqual(score.med_t(xs2), -30.0)
        self.assertEqual(score.fmt_t(xs2), "  > 30")

    def test_mixed_censoring_horizons_order_ascending_after_uncensored(self):
        # Sorted order: [0.0, 2.0, >30, >60, >60] -> index 2 is >30.
        xs = [-60.0, 2.0, -30.0, 0.0, -60.0]
        self.assertEqual(score.med_t(xs), -30.0)
        self.assertEqual(score.fmt_t(xs), "  > 30")

    def test_fmt_t_round_trips_through_dev_run_parse_score(self):
        drop = score.fmt_t([-30.0] * 2 + [0.0, 4.5, 9.0])
        rise = score.fmt_t([-60.0] * 3 + [0.0, 1.0])
        self.assertEqual(drop, "   9.0")
        self.assertEqual(rise, "  > 60")
        row = f"{'main':<16}{'halve-cable':<16}{5:>4}  0.00  0.00  0.00  0.50  0.10  0.10 {drop} {rise}  0.01  0.00"
        text = "\n".join(
            [
                "tracking against the sims truth",
                f"{'meter':<16}{'class':<16}{'n':>4}{'e10':>7}{'e50':>7}{'e90':>7}{'in25':>7}{'low':>7}{'high':>7}{'drop':>7}{'rise':>7}{'over':>7}{'under':>7}",
                row,
            ]
        )
        parsed = dev_run.parse_score(text)["tracking"][("main", "halve-cable")]
        self.assertEqual(
            (parsed["drop"], parsed["drop_censored"], parsed["rise"], parsed["rise_censored"]),
            (9.0, False, 60.0, True),
        )


if __name__ == "__main__":
    unittest.main()
