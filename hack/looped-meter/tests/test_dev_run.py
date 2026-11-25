# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""dev_run.py over a fake bench: the budget and its charge, where the record
lives, the weights check, the summary of score.py's output
(testdata/score-*.txt, captured from a hostile-phase run of the sanity
weights), the data's staleness, the provenance, the limits, and that no
command line reaches a condition outside DEV; and the real Bench's children
over a fake meter_bench (their environment, their group, their death with
the harness).

  python3 hack/looped-meter/tests/test_dev_run.py
"""

import contextlib
import hashlib
import io
import json
import math
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent
sys.path.insert(0, str(TOOLS))
sys.path.insert(0, str(TOOLS.parent / "meterbench"))

import dev_run  # noqa: E402
import score  # noqa: E402

MAIN_TEXT = (HERE / "testdata" / "score-main.txt").read_text()
LOOPED_TEXT = (HERE / "testdata" / "score-looped.txt").read_text()

# TEST's conditions, which nothing here may reach.
HELD_SEEDS = set(range(101, 133))
HELD_TRANSPORTS = {"firefox", "str0m"}
HELD_BUCKETS = {"dsl", "powerboost"}


def flags(args):
    """A meter_bench argument list's flags: {flag: value or True}. A flag
    given twice is refused: meter_bench would read its first."""
    out, i = {}, 1
    while i < len(args):
        if args[i] in out:
            raise AssertionError(f"{args[i]} given twice in {args}")
        if i + 1 < len(args) and not args[i + 1].startswith("--"):
            out[args[i]] = args[i + 1]
            i += 2
        else:
            out[args[i]] = True
            i += 1
    return out


def seeds(s):
    out = []
    for part in s.split(","):
        a, _, b = part.partition("-")
        out.extend(range(int(a), int(b or a) + 1))
    return out


def conditions(args):
    """(class, transport, bucket, seed) for every run of a bench call."""
    f = flags(args)
    return [
        (c, t, b, s)
        for c in f["--classes"].split(",")
        for t in f["--transports"].split(",")
        for b in f["--buckets"].split(",")
        for s in seeds(f["--seeds"])
    ]


def is_check(args):
    return flags(args)["--threads"] == "1"


class FakeBench:
    """Records each call; a sim makes whole runs where meter_bench would,
    and fails as `fail` says: "build", the check ("check", or
    "check-raise" for an exception), a sweep by its driver's prefix, or
    "stop" / "interrupt" (a signal or ^C in the main-driven sweep). `texts`
    are score.py's outputs; `peek` is called at each sweep, its results
    kept in `seen`."""

    def __init__(self, fail=None, texts=(MAIN_TEXT, LOOPED_TEXT), sha="b" * 64, peek=None):
        self.fail = fail
        self.texts = list(texts)
        self.sha = sha
        self.peek = peek
        self.events = []
        self.calls = []
        self.scored = []
        self.seen = []

    @property
    def builds(self):
        return [limit for kind, limit in self.events if kind == "build"]

    def build(self, limit):
        self.events.append(("build", limit))
        if self.fail == "build":
            raise dev_run.Failed(f"the build ran past {limit} s")
        return "meter_bench"

    def sha256(self):
        return self.sha

    def sim(self, args, limit):
        self.events.append(("sim", limit))
        self.calls.append(list(args))
        f = flags(args)
        if is_check(args):
            if self.fail == "check-raise":
                raise RuntimeError("the check broke")
            if self.fail == "check":
                run = Path(f["--out"]) / "steady-tcp-state" / "s1" / "main"
                weights = f["--meters"].removeprefix("looped:")
                return False, f"1 runs on 1 threads\nfailed {run}: {weights}: weights d: is missing\n0 of 1 runs done\n"
        else:
            if self.peek:
                self.seen.append(self.peek())
            if self.fail == "stop" and f["--drivers"] == "main":
                raise dev_run.Stopped("stopped by SIGTERM")
            if self.fail == "interrupt" and f["--drivers"] == "main":
                raise KeyboardInterrupt
        if self.fail and f["--drivers"].startswith(self.fail):
            return False, "416 runs on 14 threads\nfailed one\n"
        driver = f["--drivers"].removeprefix("looped:")
        driver = "looped:" + Path(driver).stem if f["--drivers"].startswith("looped:") else driver
        for c, t, b, s in conditions(args):
            run = Path(f["--out"]) / dev_run.cell(c, t, b) / f"s{s}" / driver
            run.mkdir(parents=True, exist_ok=True)
            (run / "condition.json").write_text("{}")
            (run / "node-0.jsonl").write_text('{"ev":"m","t":0}\n{"ev":"truth","t":1,"cap":1}\n')
            if "--dump-tokens" in f:
                (run / "tokens.jsonl").write_text("")
        return True, f"{len(conditions(args))} runs on 14 threads\n"

    def score(self, roots):
        self.scored.append(list(roots))
        return list(self.texts)


def git_repo(d):
    """A git repository at `d` with one empty commit."""
    d.mkdir(parents=True)
    for args in (
        ["init", "-q"],
        ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "x"],
    ):
        subprocess.run(["git", *args], cwd=d, check=True, capture_output=True)
    return d


class Case(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.state = self.tmp / "state"
        self.work = self.tmp / "work"
        self.weights = self.tmp / "src" / "w.json"
        self.weights.parent.mkdir()
        self.weights.write_text('{"format":"strims-looped/1"}\n')

    def dev(self, bench, out):
        return dev_run.Dev(state=self.state, work=self.work, bench=bench, out=out)

    def cli(self, argv, bench=None):
        """main(argv) over a fake bench: (exit code, stdout, stderr, bench)."""
        bench = bench or FakeBench()
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stderr(err):
            code = dev_run.main(argv, dev=self.dev(bench, out))
        return code, out.getvalue(), err.getvalue(), bench

    def run_cli(self, *extra, bench=None):
        return self.cli(["run", str(self.weights), "--note", "a change", *extra], bench)

    def ledger(self):
        return dev_run.Ledger(self.state / "ledger.jsonl").entries()

    def fill_ledger(self, n, **fields):
        self.state.mkdir(parents=True, exist_ok=True)
        with open(self.state / "ledger.jsonl", "w") as f:
            for i in range(1, n + 1):
                f.write(json.dumps({"n": i, "time": "t", "note": f"run {i}", "headline": {}, **fields}) + "\n")


class Budget(Case):
    def test_a_full_ledger_refuses_before_anything_runs(self):
        self.fill_ledger(20)
        code, out, err, bench = self.run_cli()
        self.assertEqual(code, 1)
        self.assertIn("budget: 0 of 20 DEV runs left", out)
        self.assertIn("spent", err)
        self.assertEqual(bench.events, [])
        self.assertEqual(len(self.ledger()), 20)
        self.assertFalse((self.state / "21").exists())

    def test_the_twentieth_run_is_the_last(self):
        self.fill_ledger(19)
        code, out, _, _ = self.run_cli()
        self.assertEqual(code, 0)
        self.assertIn("budget: 1 of 20 DEV runs left", out)
        self.assertIn("budget: 0 of 20 DEV runs left", out)
        self.assertEqual([e["n"] for e in self.ledger()], list(range(1, 21)))
        code, _, _, bench = self.run_cli()
        self.assertEqual((code, bench.events), (1, []))

    def test_every_command_prints_the_budget(self):
        self.fill_ledger(3)
        for argv in (["ledger"], ["data"], ["build"]):
            _, out, _, _ = self.cli(argv)
            self.assertIn("budget: 17 of 20 DEV runs left", out, argv)


class Charge(Case):
    """The run is charged before its first sweep, and a run that doesn't
    finish stays charged."""

    def test_a_run_is_charged_before_its_first_sweep(self):
        bench = FakeBench(peek=self.ledger)
        code, _, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 0)
        first, second = bench.seen
        (entry,) = first
        self.assertEqual((entry["n"], entry["status"]), (1, "started"))
        self.assertEqual(entry["sha256"], hashlib.sha256(self.weights.read_bytes()).hexdigest())
        self.assertNotIn("headline", entry)
        (done,) = self.ledger()
        self.assertEqual(done["status"], "done")
        self.assertIn("headline", done)

    def test_a_failed_sweep_is_spent_and_logged_failed(self):
        code, _, err, bench = self.run_cli(bench=FakeBench(fail="looped:"))
        self.assertEqual(code, 1)
        self.assertIn("the looped-driven sweep failed; run 01 is spent, marked failed in the ledger", err)
        (entry,) = self.ledger()
        self.assertEqual((entry["n"], entry["status"]), (1, "failed"))
        self.assertEqual(entry["reason"], "the looped-driven sweep failed")
        self.assertIn("wall", entry)
        self.assertGreater(entry["disk"], 0)
        self.assertEqual(bench.scored, [])
        # Its files stay: it is spent.
        self.assertTrue((self.work / "01" / "main").exists())
        self.assertTrue((self.state / "01" / "weights.json").exists())
        code, out, _, _ = self.run_cli()
        self.assertEqual(code, 0)
        self.assertNotIn("clearing", out)
        self.assertEqual([(e["n"], e["status"]) for e in self.ledger()], [(1, "failed"), (2, "done")])
        self.assertIn("budget: 18 of 20 DEV runs left", out)
        self.assertTrue((self.work / "01" / "main").exists())

    def test_a_parse_failure_is_spent_and_logged_failed(self):
        garbage = "tracking against the sims truth\nmeter           class              n    e10\nmain  steady  16  x\n"
        code, _, err, bench = self.run_cli(bench=FakeBench(texts=(garbage, LOOPED_TEXT)))
        self.assertEqual(code, 1)
        self.assertIn("score.py's output didn't parse", err)
        self.assertIn("run 01 is spent", err)
        (entry,) = self.ledger()
        self.assertEqual(entry["status"], "failed")
        self.assertIn("didn't parse", entry["reason"])
        self.assertNotIn("headline", entry)
        self.assertEqual(len(bench.scored), 1)
        # The texts that didn't parse are kept beside the snapshot.
        self.assertEqual((self.state / "01" / "score-main.txt").read_text(), garbage)
        self.assertFalse((self.state / "01" / "summary.json").exists())
        self.assertEqual(dev_run.Ledger(self.state / "ledger.jsonl").left(), 19)

    def test_a_signal_or_interrupt_marks_the_run_failed(self):
        code, _, err, _ = self.run_cli(bench=FakeBench(fail="stop"))
        self.assertEqual(code, 1)
        self.assertIn("stopped by SIGTERM; run 01 is spent", err)
        code, _, err, _ = self.run_cli(bench=FakeBench(fail="interrupt"))
        self.assertEqual(code, 130)
        self.assertEqual(
            [(e["n"], e["status"], e["reason"]) for e in self.ledger()],
            [(1, "failed", "stopped by SIGTERM"), (2, "failed", "interrupted")],
        )

    def test_a_run_killed_outright_stays_charged(self):
        # What a call killed by SIGKILL leaves: its started line and files.
        self.fill_ledger(1, status="started")
        (self.work / "01" / "main").mkdir(parents=True)
        code, out, _, _ = self.run_cli()
        self.assertEqual(code, 0)
        self.assertEqual([(e["n"], e.get("status")) for e in self.ledger()], [(1, "started"), (2, "done")])
        self.assertIn("budget: 18 of 20 DEV runs left", out)
        self.assertTrue((self.work / "01" / "main").exists())
        _, out, _, _ = self.cli(["ledger"])
        self.assertRegex(out, r"\n 1  t\s+-\s+unfinished ")


class Refused(Case):
    def test_refused_weights_spend_and_log_nothing(self):
        code, out, err, bench = self.run_cli(bench=FakeBench(fail="check"))
        self.assertEqual(code, 1)
        self.assertIn("\n  weights d: is missing", err)
        self.assertEqual(len(bench.calls), 1)
        self.assertTrue(is_check(bench.calls[0]))
        self.assertEqual(bench.scored, [])
        self.assertEqual(self.ledger(), [])
        self.assertEqual(sorted(p.name for p in self.state.iterdir()), [".lock"])
        self.assertEqual(list(self.work.iterdir()), [])
        self.assertIn("budget: 20 of 20 DEV runs left", out)

    def test_a_missing_file_spends_nothing(self):
        self.weights.unlink()
        code, _, _, bench = self.run_cli()
        self.assertEqual((code, bench.events), (1, []))
        self.assertEqual(self.ledger(), [])

    def test_the_check_is_deleted_whatever_happens(self):
        bench = FakeBench(fail="check-raise")
        with self.assertRaises(RuntimeError), contextlib.redirect_stderr(io.StringIO()):
            dev_run.main(["run", str(self.weights), "--note", "x"], dev=self.dev(bench, io.StringIO()))
        (check,) = bench.calls
        self.assertTrue(Path(flags(check)["--out"]).parent.name.startswith("check-"))
        self.assertEqual(list(self.work.iterdir()), [])
        self.assertEqual(self.ledger(), [])

    def test_a_check_a_killed_call_left_is_deleted_by_the_next(self):
        for argv in (["data"], ["run", str(self.weights), "--note", "x"]):
            left = self.work / "check-left" / "out" / "steady-tcp-state" / "s1" / "main"
            left.mkdir(parents=True)
            (left / "node-0.jsonl").write_text("{}\n")
            code, _, _, _ = self.cli(argv)
            self.assertEqual(code, 0)
            self.assertEqual(list(self.work.glob("check-*")), [], argv)


class Where(Case):
    """The record is the repository's; the bulky output the checkout's."""

    def test_the_record_lives_in_the_common_git_dir(self):
        repo = git_repo(self.tmp / "repo")
        wt = self.tmp / "wt"
        subprocess.run(["git", "worktree", "add", "-q", str(wt)], cwd=repo, check=True, capture_output=True)
        common = (repo / ".git" / "looped-meter").resolve()
        self.assertEqual(dev_run.state_root(repo), common)
        self.assertEqual(dev_run.state_root(wt), common)
        (wt / "sub").mkdir()
        self.assertEqual(dev_run.state_root(wt / "sub"), common)
        for checkout in (repo, wt):
            d = dev_run.Dev(repo=checkout, bench=FakeBench())
            self.assertEqual(d.ledger.path, common / "ledger.jsonl")
            self.assertEqual(d.work, checkout / "target" / "looped-meter" / "dev")

    def test_no_git_dir_refuses(self):
        plain = self.tmp / "plain"
        plain.mkdir()
        with self.assertRaises(dev_run.Failed):
            dev_run.state_root(plain)
        with self.assertRaises(dev_run.Failed):
            dev_run.Dev(repo=plain, bench=FakeBench())

    def test_the_small_files_are_the_records_and_the_sweeps_the_checkouts(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 0)
        self.assertEqual(
            sorted(p.name for p in (self.state / "01").iterdir()),
            ["score-looped.txt", "score-main.txt", "snapshot.json", "summary.json", "weights.json"],
        )
        self.assertEqual(sorted(p.name for p in (self.work / "01").iterdir()), ["looped", "main"])
        (entry,) = self.ledger()
        self.assertEqual((entry["summary"], entry["sweeps"]), (str(self.state / "01" / "summary.json"), str(self.work / "01")))
        self.assertEqual(json.loads((self.state / "01" / "summary.json").read_text())["sweeps"], str(self.work / "01"))


class Run(Case):
    def test_a_run_snapshots_sweeps_scores_and_logs(self):
        script = self.weights.parent / "write_weights.py"
        script.write_text("print('weights')\n")
        code, out, _, bench = self.run_cli()
        self.assertEqual(code, 0)
        nn, sweeps = self.state / "01", self.work / "01"
        snap = nn / "weights.json"
        self.assertEqual(snap.read_bytes(), self.weights.read_bytes())
        self.assertEqual((nn / "write_weights.py").read_bytes(), script.read_bytes())
        sha = hashlib.sha256(self.weights.read_bytes()).hexdigest()
        snapshot = json.loads((nn / "snapshot.json").read_text())
        self.assertEqual(snapshot["sha256"], sha)
        self.assertEqual(snapshot["write_weights_sha256"], hashlib.sha256(script.read_bytes()).hexdigest())
        check, main, looped = bench.calls
        self.assertTrue(is_check(check))
        meters = f"main,oracle,looped:{snap}"
        for args, out_dir, driver in ((main, sweeps / "main", "main"), (looped, sweeps / "looped", f"looped:{snap}")):
            f = flags(args)
            self.assertEqual((f["--out"], f["--drivers"], f["--meters"]), (str(out_dir), driver, meters))
            self.assertNotIn("--record", f)
            self.assertNotIn("--dump-tokens", f)
            self.assertNotIn("--force", f)
            self.assertEqual(f["--threads"], str(dev_run.threads()))
        self.assertEqual(bench.scored, [[sweeps / "main", sweeps / "looped"]])
        self.assertEqual((nn / "score-main.txt").read_text(), MAIN_TEXT)
        self.assertEqual((nn / "score-looped.txt").read_text(), LOOPED_TEXT)
        (entry,) = self.ledger()
        self.assertEqual((entry["n"], entry["status"]), (1, "done"))
        self.assertEqual(entry["sha256"], sha)
        self.assertEqual(entry["note"], "a change")
        self.assertEqual(entry["summary"], str(nn / "summary.json"))
        for key in ("time", "wall", "disk", "headline", "phase"):
            self.assertIn(key, entry)
        summary = json.loads((nn / "summary.json").read_text())
        self.assertEqual(summary["headline"], entry["headline"])
        self.assertIn("closed loop", out)
        self.assertIn("looped beside main", out)
        self.assertIn("budget: 19 of 20 DEV runs left", out)
        _, out, _, _ = self.cli(["ledger"])
        self.assertIn("a change", out)

    def test_a_snapshot_without_a_script_records_none(self):
        self.run_cli()
        self.assertFalse((self.state / "01" / "write_weights.py").exists())
        self.assertIsNone(self.ledger()[0]["write_weights_sha256"])

    def test_a_bench_rebuilt_during_the_run_fails_it(self):
        class Rebuilt(FakeBench):
            def sim(self, args, limit):
                ok = super().sim(args, limit)
                self.sha = "c" * 64
                return ok

        code, _, err, _ = self.run_cli(bench=Rebuilt())
        self.assertEqual(code, 1)
        self.assertIn("rebuilt during the run", err)
        self.assertEqual(self.ledger()[0]["status"], "failed")


class Provenance(Case):
    def test_the_snapshot_and_ledger_say_what_ran(self):
        code, _, _, bench = self.run_cli(bench=FakeBench(sha="d" * 64))
        self.assertEqual(code, 0)
        snapshot = json.loads((self.state / "01" / "snapshot.json").read_text())
        (entry,) = self.ledger()
        p = dev_run.provenance()
        for d in (snapshot, entry):
            self.assertEqual(d["bench_sha256"], "d" * 64)
            self.assertEqual(d["commit"], p["commit"])
            self.assertIsInstance(d["dirty"], bool)
            self.assertEqual(d["dirty"], p["dirty"])

    def test_dirty_is_changes_under_crates_or_meterbench(self):
        repo = git_repo(self.tmp / "repo")
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
        self.assertEqual(dev_run.provenance(repo), {"commit": head, "dirty": False})
        (repo / "hack" / "other").mkdir(parents=True)
        (repo / "hack" / "other" / "y.py").write_text("")
        self.assertFalse(dev_run.provenance(repo)["dirty"])
        for path in ("crates/strims-sim/x.rs", "hack/meterbench/z.py"):
            f = repo / path
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text("")
            self.assertTrue(dev_run.provenance(repo)["dirty"], path)
            f.unlink()
        self.assertFalse(dev_run.provenance(repo)["dirty"])


class Wall(Case):
    def test_a_run_after_a_build_ends_inside_15_minutes(self):
        self.assertLess(dev_run.FRESH_LIMIT + dev_run.CHECK_LIMIT + 2 * dev_run.SWEEP_LIMIT + dev_run.SCORE_LIMIT, 15 * 60)
        self.assertLess(dev_run.BUILD_LIMIT, 15 * 60)

    def test_run_builds_briefly_before_the_check_and_limits_each_step(self):
        _, _, _, bench = self.run_cli()
        L = dev_run
        self.assertEqual(
            bench.events, [("build", L.FRESH_LIMIT), ("sim", L.CHECK_LIMIT), ("sim", L.SWEEP_LIMIT), ("sim", L.SWEEP_LIMIT)]
        )
        _, _, _, bench = self.cli(["data"])
        self.assertEqual(bench.events, [("build", L.FRESH_LIMIT), ("sim", L.SWEEP_LIMIT)])

    def test_build_is_its_own_step(self):
        code, out, _, bench = self.cli(["build"], FakeBench(sha="e" * 64))
        self.assertEqual(code, 0)
        self.assertEqual(bench.events, [("build", dev_run.BUILD_LIMIT)])
        self.assertIn("sha256 " + "e" * 64, out)
        self.assertEqual(self.ledger(), [])

    def test_a_build_run_cant_finish_spends_nothing(self):
        code, _, err, bench = self.run_cli(bench=FakeBench(fail="build"))
        self.assertEqual(code, 1)
        self.assertIn(f"ran past {dev_run.FRESH_LIMIT} s; nothing is spent", err)
        self.assertIn("dev_run.py build", err)
        self.assertEqual((bench.calls, self.ledger()), ([], []))


class Data(Case):
    def test_data_sweeps_once_and_a_partial_one_resumes(self):
        code, out, _, bench = self.cli(["data"])
        self.assertEqual(code, 0)
        (call,) = bench.calls
        f = flags(call)
        self.assertEqual((f["--drivers"], f["--meters"]), ("main", "main,oracle"))
        self.assertTrue(f["--record"] and f["--dump-tokens"])
        self.assertNotIn("--force", f)
        self.assertEqual(f["--out"], str(self.work / "data"))
        self.assertEqual(len(conditions(call)), 13 * 8 * 2 * 2)
        self.assertTrue((self.work / "data" / "data.json").exists())
        code, out, _, bench = self.cli(["data"])
        self.assertEqual((code, len(bench.builds), bench.calls), (0, 1, []))
        self.assertIn("complete", out)
        (self.work / "data" / "thin-chromium-state-cable" / "s8" / "main" / "tokens.jsonl").unlink()
        _, out, _, bench = self.cli(["data"])
        self.assertEqual(len(bench.calls), 1)
        self.assertIn("1 of 416", out)
        _, _, _, bench = self.cli(["data", "--phase", "hostile"])
        self.assertEqual(len(conditions(bench.calls[0])), 15 * 8 * 2 * 2)

    def test_data_json_records_the_build(self):
        self.cli(["data"], FakeBench(sha="a" * 64))
        info = json.loads((self.work / "data" / "data.json").read_text())
        p = dev_run.provenance()
        self.assertEqual((info["bench_sha256"], info["commit"], info["dirty"]), ("a" * 64, p["commit"], p["dirty"]))
        self.assertEqual((info["phase"], info["runs"]), ("honest", 416))
        self.assertIsNotNone(info["wall"])

    def test_data_from_another_build_is_made_again(self):
        self.cli(["data"], FakeBench(sha="a" * 64))
        marker = self.work / "data" / "steady-tcp-state" / "s1" / "main" / "marker"
        marker.write_text("")
        code, out, _, bench = self.cli(["data"], FakeBench(sha="f" * 64))
        self.assertEqual(code, 0)
        self.assertIn(f"is stale: made by meter_bench {'a' * 12}", out)
        self.assertIn(f"not this build's {'f' * 12}", out)
        self.assertFalse(marker.exists())
        self.assertEqual(len(conditions(bench.calls[0])), 416)
        self.assertEqual(json.loads((self.work / "data" / "data.json").read_text())["bench_sha256"], "f" * 64)
        # Without data.json, data/'s maker is unknown: stale too.
        (self.work / "data" / "data.json").unlink()
        _, out, _, bench = self.cli(["data"], FakeBench(sha="f" * 64))
        self.assertIn("made by an unrecorded meter_bench", out)
        self.assertEqual(len(conditions(bench.calls[0])), 416)

    def test_a_failed_data_sweep_resumes_on_the_same_build(self):
        code, _, _, _ = self.cli(["data"], FakeBench(fail="main"))
        self.assertEqual(code, 1)
        info = json.loads((self.work / "data" / "data.json").read_text())
        self.assertEqual((info["bench_sha256"], info["wall"]), ("b" * 64, None))
        _, out, _, bench = self.cli(["data"])
        self.assertNotIn("stale", out)
        self.assertEqual(len(bench.calls), 1)


class HeldOut(Case):
    def test_no_flag_takes_a_condition(self):
        w = str(self.weights)
        for argv in (
            ["run", w, "--note", "x", "--seeds", "101-132"],
            ["run", w, "--note", "x", "--transports", "firefox"],
            ["run", w, "--note", "x", "--buckets", "dsl"],
            ["run", w, "--note", "x", "--classes", "steady"],
            ["run", w, "--note", "x", "--phase", "test"],
            ["run", w, "--note", "x", "--se", "101"],
            ["run", w, "--note", "x", "--", "--seeds", "101"],
            ["data", "--seeds", "101-132"],
            ["data", "--transports", "str0m"],
            ["data", "--buckets", "powerboost"],
            ["data", "--phase", "all"],
            ["data", "--ph", "hostile", "--seeds", "101"],
            ["ledger", "--seeds", "101"],
            ["build", "--seeds", "101"],
            ["test"],
        ):
            bench = FakeBench()
            with self.assertRaises(SystemExit) as e, contextlib.redirect_stderr(io.StringIO()):
                dev_run.main(argv, dev=self.dev(bench, io.StringIO()))
            self.assertEqual(e.exception.code, 2, argv)
            self.assertEqual(bench.events, [], argv)

    def test_every_bench_call_stays_in_dev(self):
        calls = []
        for phase in sorted(dev_run.PHASES):
            self.state, self.work = self.tmp / f"state-{phase}", self.tmp / f"work-{phase}"
            for argv in (["data", "--phase", phase], ["run", str(self.weights), "--note", "x", "--phase", phase]):
                code, _, _, bench = self.cli(argv)
                self.assertEqual(code, 0)
                calls += [(phase, c) for c in bench.calls]
        self.assertEqual(len(calls), 2 * (1 + 3))
        for phase, args in calls:
            self.assertEqual(flags(args)["--have"], "off")
            for c, t, b, s in conditions(args):
                self.assertIn(s, range(1, 9))
                self.assertNotIn(s, HELD_SEEDS)
                self.assertIn(t, ("tcp", "chromium"))
                self.assertNotIn(t, HELD_TRANSPORTS)
                self.assertIn(b, ("off", "cable"))
                self.assertNotIn(b, HELD_BUCKETS)
                self.assertIn(c, dev_run.PHASES[phase])
                if phase == "honest":
                    self.assertNotIn(c, ("byzantine", "byzclean"))

    def test_the_conditions_are_dev_alone(self):
        for phase in dev_run.PHASES:
            for cell, s in dev_run.runs(phase):
                self.assertIn(s, range(1, 9))
                for held in HELD_TRANSPORTS | HELD_BUCKETS:
                    self.assertNotIn(held, cell.split("-"))

    def test_a_repeated_flag_is_refused(self):
        with self.assertRaises(AssertionError):
            flags(["sim", "--seeds", "1-8", "--seeds", "101-132"])
        with self.assertRaises(AssertionError):
            flags(["sim", "--record", "--record"])


class Summary(unittest.TestCase):
    def test_the_summary_reads_the_captured_tables(self):
        s = dev_run.summarize("hostile", MAIN_TEXT, LOOPED_TEXT)
        self.assertEqual([r["row"] for r in s["rows"]], dev_run.rows("hostile"))
        self.assertEqual(len(s["rows"]), 30)
        rows = {r["row"]: r for r in s["rows"]}
        # looped:weights  steady  16  -1.41  -0.79  -0.04  0.26  0.56  0.00  -  -  0.00  0.01
        self.assertEqual(
            rows["steady"]["tracking"]["looped"],
            {
                "n": 16,
                "e10": -1.41,
                "e50": -0.79,
                "e90": -0.04,
                "in25": 0.26,
                "low": 0.56,
                "high": 0.0,
                "drop": None,
                "drop_censored": False,
                "rise": None,
                "rise_censored": False,
                "over": 0.0,
                "under": 0.01,
            },
        )
        # main  halve  16 ... 1.6  > 30 (main-driven); looped:weights  halve ... 0.0  > 30 (looped-driven)
        t = rows["halve"]["tracking"]["main"]
        self.assertEqual((t["drop"], t["drop_censored"], t["rise"], t["rise_censored"]), (1.6, False, 30.0, True))
        t = rows["halve"]["tracking_closed"]["looped"]
        self.assertEqual((t["drop"], t["rise"], t["rise_censored"]), (0.0, 30.0, True))
        # main  steady  16  116  2558  0.061  1714  -  2.0  -  0.002 (main-driven)
        self.assertEqual(
            rows["steady"]["loop"]["main"],
            {"n": 16, "lag50": 116.0, "lag99": 2558.0, "late": 0.061, "ans99": 1714.0, "slow99": None, "copies": 2.0, "oracle": None, "probe": 0.002},
        )
        # looped:weights  slow  16  -  -  -  478  40119  1.0  -  0.003 (looped-driven)
        loop = rows["slow"]["loop"]["looped"]
        self.assertEqual((loop["lag99"], loop["late"], loop["slow99"], loop["copies"]), (None, None, 40119.0, 1.0))
        # looped:weights  32  med  0.00  max  1.00; main  32  med  0.00  max  1.15 (looped-driven)
        sens = s["sensitivity"]
        self.assertEqual(set(sens), {"main_driven", "looped_driven"})
        self.assertEqual(sens["main_driven"]["looped"], {"n": 32, "med": 0.0, "max": 1.0})
        self.assertEqual(sens["looped_driven"]["main"], {"n": 32, "med": 0.0, "max": 1.15})
        self.assertIsNotNone(rows["byzantine"]["tracking"]["looped"])
        # The honest phase's 26 rows of the same tables: run 01 of the
        # harness check, with slow (no looped-driven lag99 against main's
        # 2370) a failure.
        h = dev_run.summarize("honest", MAIN_TEXT, LOOPED_TEXT)["headline"]
        self.assertEqual((h["rows"], h["e50_rows"], h["in25_rows"], h["lag99_rows"], h["lag99_failures"]), (26, 26, 26, 26, 1))
        self.assertAlmostEqual(h["e50"], 1.125)
        self.assertEqual(h["in25"], 0.0)
        self.assertAlmostEqual(h["lag99"], 0.08396, places=5)
        ref = dev_run.summarize("honest", MAIN_TEXT, LOOPED_TEXT)["reference"]
        self.assertAlmostEqual(ref["e50"], 0.375)
        self.assertAlmostEqual(ref["in25"], 6 / 26)
        self.assertEqual((ref["lag99"], ref["lag99_failures"]), (1.0, 0))

    def test_a_row_without_a_looped_lag99_is_a_failure(self):
        def row(e50, in25, lo, lm):
            t = None if e50 is None else {"e50": e50, "in25": in25}
            return {"tracking": {"looped": t}, "loop": {"looped": None if lo is False else {"lag99": lo}, "main": {"lag99": lm}}}

        summary = {
            "rows": [
                row(-0.2, 0.6, 100.0, 200.0),  # 0.5
                row(0.4, 0.3, None, 300.0),  # a failure: +inf
                row(None, None, False, 400.0),  # no looped row at all: a failure
                row(0.1, 0.9, 50.0, None),  # main has none: left out
            ]
        }
        h = dev_run.headline(summary)
        self.assertEqual(h["rows"], 4)
        self.assertEqual((h["lag99_rows"], h["lag99_failures"]), (3, 2))
        self.assertEqual(h["lag99"], math.inf)
        self.assertEqual((h["e50_rows"], h["in25_rows"]), (3, 3))
        self.assertAlmostEqual(h["e50"], 0.2)
        self.assertEqual(h["in25"], 2 / 4)
        self.assertEqual(json.loads(json.dumps(h))["lag99"], math.inf)
        text = "\n".join(dev_run.head_text(h))
        self.assertIn("over 3 of 4 rows (1 without readings)", text)
        self.assertIn("of 4 rows (1 without readings, counted under)", text)
        self.assertIn("lag99        xinf  over 3 rows, 2 failed (no looped-driven lag99, +inf); 1 rows where main has none", text)
        # One failure of three pushes the median up but doesn't take it.
        summary["rows"][2] = row(0.3, 0.5, 900.0, 300.0)
        self.assertEqual(dev_run.headline(summary)["lag99"], 3.0)

    def test_a_value_past_its_width_reads_apart(self):
        header = next(line for line in MAIN_TEXT.splitlines() if line.startswith("meter "))
        gw = header.index(" n ") + 2 - 4 - 16
        f, ft = score.fmt, score.fmt_t
        row = (
            f"{'looped:weights':<16}{'steady':<{gw}}{16:>4}{f(1000.0, 7)}{f(-0.5, 7)}{f(1000.0, 7)}"
            f"{f(0.5, 7)}{f(None, 7)}{f(0.0, 7)} {ft([-123.0])} {ft([4.25])}{f(0.0, 7)}{f(1.0, 7)}"
        )
        loop_header = next(line for line in MAIN_TEXT.splitlines() if line.startswith("driver "))
        loop = (
            f"{'looped:weights':<16}{'steady':<{gw}}{16:>4}{f(90000, 8, 0)}{f(None, 8, 0)}{f(0.5, 7, 3)}"
            f"{f(9e4, 8, 0)}{f(None, 8, 0)}{f(12.5, 7, 1)}{f(None, 7, 1)}{f(0.25, 7, 3)}"
        )
        text = "\n".join(["tracking against the sims truth", header, row, "", "closed loop (ms; shares)", loop_header, loop])
        p = dev_run.parse_score(text)
        t = p["tracking"][("looped:weights", "steady")]
        self.assertEqual((t["n"], t["e10"], t["e50"], t["e90"], t["in25"], t["low"]), (16, 1000.0, -0.5, 1000.0, 0.5, None))
        self.assertEqual((t["drop"], t["drop_censored"], t["rise"], t["rise_censored"]), (123.0, True, 4.2, False))
        self.assertEqual((t["over"], t["under"]), (0.0, 1.0))
        lp = p["loop"][("looped:weights", "steady")]
        self.assertEqual(
            (lp["lag50"], lp["lag99"], lp["late"], lp["ans99"], lp["copies"], lp["probe"]), (9e4, None, 0.5, 9e4, 12.5, 0.25)
        )

    def test_a_row_it_cant_read_is_an_error(self):
        header = next(line for line in MAIN_TEXT.splitlines() if line.startswith("meter "))
        with self.assertRaises(ValueError):
            dev_run.parse_score("tracking against\n" + header + "\nmain            steady       16  x\n")


# A fake meter_bench: `--out <dir> --mode env|sleep|tree`. env writes its
# environment's names to <dir>/env.json; sleep writes its pid to
# <dir>/pids.json and sleeps; tree starts a child first and writes both.
FAKE_BENCH = """\
import json, os, subprocess, sys, time
out = sys.argv[sys.argv.index("--out") + 1]
mode = sys.argv[sys.argv.index("--mode") + 1]
os.makedirs(out, exist_ok=True)
if mode == "env":
    json.dump(sorted(os.environ), open(os.path.join(out, "env.json"), "w"))
    sys.exit(0)
pids = [os.getpid()]
if mode == "tree":
    pids.append(subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"]).pid)
with open(os.path.join(out, "pids.tmp"), "w") as f:
    json.dump(pids, f)
os.replace(os.path.join(out, "pids.tmp"), os.path.join(out, "pids.json"))
time.sleep(60)
"""

# A harness that runs the fake bench (argv: tools dir, fake, out dir).
DRIVER = """\
import sys
sys.path.insert(0, sys.argv[1])
import dev_run
b = dev_run.Bench()
b.path = sys.argv[2]
b.sim(["sim", "--out", sys.argv[3], "--mode", "sleep"], 60)
"""


def alive(pid):
    """Whether `pid` runs (a zombie doesn't)."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except FileNotFoundError:
        return False
    return stat.rsplit(")", 1)[1].split()[0] != "Z"


def wait_for(cond, limit=10.0):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        if cond():
            return True
        time.sleep(0.05)
    return cond()


@unittest.skipUnless(sys.platform.startswith("linux"), "the parent-death signal is Linux's")
class Children(unittest.TestCase):
    """The real Bench's children, over a fake meter_bench."""

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.fake = self.tmp / "meter_bench"
        self.fake.write_text(f"#!{sys.executable}\n" + FAKE_BENCH)
        self.fake.chmod(0o755)
        self.bench = dev_run.Bench()
        self.bench.path = str(self.fake)
        self.out = self.tmp / "out"
        self.pids = []
        self.addCleanup(self.reap)

    def reap(self):
        for pid in self.pids:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, 9)

    def read_pids(self):
        wait_for(lambda: (self.out / "pids.json").exists())
        self.pids = json.loads((self.out / "pids.json").read_text())
        return self.pids

    def test_no_strims_variable_reaches_a_child(self):
        keep = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(keep)))
        os.environ.update({"STRIMS_SIM_TICK_US": "1000", "STRIMS_SIM_RTC": "x", "STRIMS_X": "y", "NOT_STRIMS": "z"})
        ok, _ = self.bench.sim(["sim", "--out", str(self.out), "--mode", "env"], 30)
        self.assertTrue(ok)
        names = json.loads((self.out / "env.json").read_text())
        self.assertEqual([n for n in names if n.startswith("STRIMS_")], [])
        self.assertIn("NOT_STRIMS", names)
        self.assertIn("PATH", names)

    def test_past_its_limit_the_bench_and_its_children_die(self):
        start = time.monotonic()
        ok, err = self.bench.sim(["sim", "--out", str(self.out), "--mode", "tree"], 2)
        self.assertFalse(ok)
        self.assertIn("ran past 2 s, stopped", err)
        self.assertLess(time.monotonic() - start, 10)
        for pid in self.read_pids():
            self.assertTrue(wait_for(lambda: not alive(pid), 5), pid)

    def test_the_bench_dies_with_a_harness_killed_outright(self):
        harness = subprocess.Popen([sys.executable, "-c", DRIVER, str(TOOLS), str(self.fake), str(self.out)])
        self.addCleanup(lambda: harness.poll() is None and harness.kill())
        (pid,) = self.read_pids()
        self.assertTrue(alive(pid))
        harness.kill()
        harness.wait()
        self.assertTrue(wait_for(lambda: not alive(pid), 5))


if __name__ == "__main__":
    unittest.main()
