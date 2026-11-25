# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""run.sh's node lists (TIMER_LOG, LINK_LOG, TRACE_SCTP): each refuses a
word naming no node of the run's with its one line, an index past the
shell's integers too, and passes the nodes it has, run.sh stopping at a
later setting's refusal before it starts anything.

  python3 hack/testbed/tests/test_run.py
"""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

RUN = Path(__file__).resolve().parent.parent / "run.sh"
LISTS = ("TIMER_LOG", "LINK_LOG", "TRACE_SCTP")


def run(**settings):
    """run.sh's exit status and stderr with `settings` alone, into an out
    dir it never makes (each refusal comes first)."""
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "out"
        env = {k: os.environ[k] for k in ("PATH", "HOME") if k in os.environ}
        p = subprocess.run(["bash", str(RUN), str(out)], env={**env, **settings}, capture_output=True, text=True,
                           timeout=60)
        assert not out.exists(), "run.sh made its out dir before refusing"
        return p.returncode, p.stderr


class NodeLists(unittest.TestCase):
    def test_a_word_naming_no_node_of_the_runs_is_refused_with_one_line(self):
        for k in LISTS:
            for v in ("99999999999999999999", "9223372036854775808", "18446744073709551616", "4", "10", "01",
                      "-1", "x", "seed", "0 99999999999999999999", "all 4"):
                with self.subTest(k=k, v=v):
                    self.assertEqual(run(**{k: v}), (1, f"{k}={v}: all, or node indices of the run's 0 to 3\n"))
            # Two-digit runs: the last viewer passes, one more digit or
            # one more node is refused.
            for v in ("13", "100", "99999999999999999999"):
                with self.subTest(k=k, v=v, viewers=12):
                    self.assertEqual(run(VIEWERS="12", **{k: v}),
                                     (1, f"{k}={v}: all, or node indices of the run's 0 to 12\n"))

    def test_the_runs_nodes_pass(self):
        # Each list passes to the setting run.sh reads next, whose refusal
        # stops it.
        for viewers, nodes in (("3", "3 0 all"), ("12", "12 0 9")):
            with self.subTest(viewers=viewers):
                self.assertEqual(run(VIEWERS=viewers, TIMER_LOG=nodes, TIMER_PROBE="2"),
                                 (1, "TIMER_PROBE=2: 1 or 0\n"))
                self.assertEqual(run(VIEWERS=viewers, LINK_LOG=nodes, TRACE_SCTP="x"),
                                 (1, f"TRACE_SCTP=x: all, or node indices of the run's 0 to {viewers}\n"))
                # Every node native: TRACE_SCTP's nodes passed, the first of
                # them refused as no Chromium node.
                self.assertEqual(run(VIEWERS=viewers, TRACE_SCTP=nodes),
                                 (1, "TRACE_SCTP: node 0 is native, not chromium\n"))


if __name__ == "__main__":
    unittest.main()
