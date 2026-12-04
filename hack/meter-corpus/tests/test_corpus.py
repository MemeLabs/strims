#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The corpus's spec, and its harness over a made-up sim and meter_bench:

    python3 hack/meter-corpus/tests/test_corpus.py
"""

import collections
import contextlib
import io
import json
import os
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import corpus  # noqa: E402
import corpus_spec  # noqa: E402
import driven_spec  # noqa: E402
import harness  # noqa: E402
import supplement_spec  # noqa: E402

# In every made-up truth row and nowhere else.
TRUTH = 987654321

# A sim that writes what a recorded one does: host 0 and host 1, host 1 in two
# incarnations, the first of which crashed. A "capture" is JSON, its records
# among them.
SIM = f"""#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
env = {{k[11:]: v for k, v in os.environ.items() if k.startswith("STRIMS_SIM_")}}
mode = env.get("MODE", "")
seed = env["SEED"]
assert env["JOB"] == "1" and sys.argv[1] == "{harness.TEST}"
if mode == "crash":
    print("something {TRUTH}")
    sys.exit(101)
if mode == "hang" or (mode == "once" and not Path(env["ONCE"]).exists()):
    if "ONCE" in env:
        Path(env["ONCE"]).touch()
    if "PID" in env:
        Path(env["PID"]).write_text(str(os.getpid()))
    time.sleep(60)
if mode == "killed":
    os.kill(os.getpid(), 9)
if mode == "oom":
    print("memory allocation of 4096 bytes failed", flush=True)
    os.abort()
if mode == "enospc":
    print("thread panicked at 'writing: No space left on device (os error 28)'")
    sys.exit(101)
out = Path(env["METER_CAPTURE"]) / "{harness.SWEEP}" / f"seed-{{seed}}"
out.mkdir(parents=True)
failure = "invariant at 5 ms: seed 1 ppspp messages rejected as invalid" if mode == "invalid" else None
if mode == "enospc-row":
    failure = "meter capture: a.ppcap: No space left on device (os error 28)"
lines = [{{"version": 1, "failure": failure}}]
files = [("a" * 16, 0, 0, 1_000_000_000), ("b" * 16, 1, 0, 1_000_000_000), ("c" * 16, 1, 1, 1_000_000_000)]
firsts = {{"a" * 16: 0, "b" * 16: 500, "c" * 16: 3000}}
# The meter each node had: the driver's where it drives but in "undriven",
# host 1's the uplink meter in "other-meter", and none that read in "unread".
meter = "{driven_spec.METER}" if "{driven_spec.DRIVER}" in env["EXP"].split(",") and mode != "undriven" else "main"
meter = None if mode == "unread" else meter
for stem, host, incarnation, t0 in files:
    if mode == "off-grid" and host:
        t0 += 1_000_000
    name = stem + ".ppcap"
    (out / name).write_text(json.dumps({{"host": host, "incarnation": incarnation, "t0_ns": t0,
        "first_ns": t0 + firsts[stem] * 1_000_000,
        "last_ns": t0 + (firsts[stem] + (1000 if stem[0] == "b" else 2000)) * 1_000_000,
        "reading": "main's", "exp": env["EXP"], "meter": "uplink" if mode == "other-meter" and host else meter}}))
    lines.append({{"file": name, "host": host, "incarnation": incarnation, "t0_ns": t0,
        "crashed": stem[0] == "b"}})
(out / "meter-nodes.jsonl").write_text("".join(json.dumps(x) + "\\n" for x in lines))
tables = Path(env["OUT"])
tables.mkdir(parents=True)
rows = ["t_ms,node,avail_bps,capacity_bps,budget_capacity_bps,rate_bps,bytes_written"]
for t in range(0, 6000, 1000):
    for host in (0, 1):
        rows.append(f"{{t}},{{host}},{TRUTH},{{t + host}},,{{t}},{{t}}")
if mode == "garbled":
    rows.append("7000,0,{TRUTH}x,1,,1,1")
if mode == "moved" and "CORPUS_LINK" in env:
    rows[-1] += "1"
(tables / "meter_samples.csv").write_text("\\n".join(rows) + "\\n")
# The link figures: what the upload left until it begins, and more after.
if "CORPUS_LINK" in env and mode != "no-link":
    under = 1 if mode == "under" else -7
    Path(env["CORPUS_LINK"]).write_text(json.dumps(
        {{"1": [[t, {TRUTH} - (under if t > 1000 else 0)] for t in range(0, 6000, 1000)]}}))
if mode != "silent":
    print('CORPUS_COMPETING {{"1": [[1000, 2000]]}}')
sys.exit(0)
"""

BENCH = """#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
command, run = sys.argv[1], Path(sys.argv[2])
if os.path.exists(__file__ + ".hang"):
    import time
    time.sleep(60)
lines = [json.loads(x) for x in (run / "meter-nodes.jsonl").read_text().splitlines()][1:]
if command == "capture":
    for x in lines:
        node = json.loads((run / x["file"]).read_text())
        print(json.dumps({"file": str(run / x["file"]), "role": "relay" if x["host"] else "seed",
                          **{m: int(node["meter"] == m) for m in ("main", "uplink", "carried")}}))
    print(json.dumps({"runs": 1, "files": len(lines), "failed": 0, "mismatches": 0}))
else:
    out = Path(sys.argv[3])
    out.mkdir(parents=True)
    for x in lines:
        node = json.loads((run / x["file"]).read_text())
        subprocess.run(["zstd", "-q", "-o", out / (x["file"] + ".zst")], input=b"records alone", check=True)
        shift = 500_000_000
        if os.path.exists(__file__ + ".other"):
            (out / (x["file"] + ".zst")).write_bytes(b"others")
        print(json.dumps({**x, "records": 3, "readings": 1, "shift_ns": shift,
                          "first_ns": node["first_ns"] - shift, "last_ns": node["last_ns"] - shift}))
"""


def runs(modes=("", "", "", "", "invalid"), **more):
    out = []
    for i, mode in enumerate(modes):
        split = "dev" if i % 2 == 0 else "test"
        env = {**corpus_spec.ENV, "CORPUS": "star", **({"MODE": mode} if mode else {}), **more}
        out.append(corpus_spec.Run(split, "secretfamily", i, "tcp", "off", 1 + i, "push-read", env,
                                   False, False, False))
    return out


def driven_runs(modes=("", "")):
    """Runs of the driven set's split and driver."""
    return [corpus_spec.Run(driven_spec.SPLIT, "secretfamily", i, "tcp", "off", driven_spec.SEEDS[i], driven_spec.EXP,
                            {**corpus_spec.ENV, "CORPUS": "star", **({"MODE": mode} if mode else {})},
                            False, False, False) for i, mode in enumerate(modes)]


class Fixture(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.tools = {}
        for name, text in (("sim", SIM), ("meter_bench", BENCH)):
            path = self.tmp / name
            path.write_text(text)
            path.chmod(0o755)
            self.tools[name] = path
        self.said = []

    def corpus(self, the_runs, root="c", spec="spec", **limits):
        limits = {"strict": False, "max_refused": 1, "max_refused_family": 1, **limits}
        c = harness.Corpus(self.tmp / root / "private", self.tmp / root / "inputs", the_runs, spec,
                           say=self.said.append, **limits)
        c.open()
        self.addCleanup(c.close)
        return c

    def record(self, c, **more):
        return c.record(self.tools, 3, free_gb=0, **more)

    def files(self, c):
        return sorted(p.relative_to(c.inputs) for p in c.inputs.rglob("*") if p.is_file())


class Linking(Fixture):
    def recorded(self, modes=("", ""), root="c"):
        c = self.corpus(runs(modes), root=root)
        self.assertTrue(self.record(c))
        (c.private / "bin").mkdir(exist_ok=True)
        shutil.copy2(self.tools["meter_bench"], c.private / "bin" / "meter_bench")
        return c

    def kept(self, c):
        return {p: p.read_bytes() for top in (c.private / "truth", c.inputs)
                for p in top.rglob("*") if p.is_file()}

    def test_link_figures_are_added_beside_the_recorded_corpus(self):
        c = self.recorded()
        before = self.kept(c)
        self.assertTrue(c.link(self.tools["sim"], 2))
        self.assertEqual(self.kept(c), before)
        for run in c.runs:
            rid = c.run_id(run)
            got = json.loads((c.private / "link" / run.split / f"{rid}.json").read_text())
            # The nodes of the host with competing uploads alone, a figure a
            # row of its truth.
            self.assertEqual(got, {c.node_id(run, 1, 0): [TRUTH], c.node_id(run, 1, 1): [TRUTH + 7] * 3})
            manifest = json.loads((c.private / f"link-{run.split}.json").read_text())
            self.assertEqual(manifest, {rid: harness.sha256(c.private / "link" / run.split / f"{rid}.json")})
        self.assertEqual(list((c.private / "work").iterdir()), [])
        self.assertNotIn(str(TRUTH)[:6], "\n".join(self.said))
        # Again, and nothing is run.
        self.assertTrue(c.link(self.tmp / "no-sim", 2))
        # A published split's figures stay.
        rid = c.run_id(c.runs[0])
        (c.private / "link" / "dev" / f"{rid}.json").write_text("{}")
        with self.assertRaisesRegex(harness.Failed, "aren't its link manifest's"):
            c.link(self.tools["sim"], 2)

    def test_link_figures_take_calls_until_whole(self):
        c = self.recorded()
        self.assertFalse(c.link(self.tools["sim"], 2, limit=0))
        self.assertEqual(list(c.private.glob("link-*.json")), [])
        self.assertTrue(c.link(self.tools["sim"], 2))

    def test_a_run_that_isnt_the_recorded_one_adds_nothing(self):
        for mode, said in (("moved", "truth isn't the recorded"), ("no-link", "wrote no link figures"),
                           ("under", "aren't its truth's rows'"), ("", "inputs aren't the recorded")):
            self.said.clear()
            c = self.recorded((mode, ""), root=mode or "inputs")
            other = c.private / "bin" / "meter_bench.other"
            if not mode:
                other.touch()
            with self.assertRaisesRegex(harness.Failed, "link figures failed"):
                c.link(self.tools["sim"], 2)
            bad, good = (c.run_id(r) for r in c.runs)
            text = "\n".join(self.said)
            self.assertIn(f"{bad}: ", text)
            self.assertIn(said, text)
            self.assertNotIn(str(TRUTH)[:6], text)
            self.assertFalse((c.private / "link" / "dev" / f"{bad}.json").exists())
            self.assertFalse((c.private / "link-dev.json").exists())
            self.assertEqual((c.private / "link-test.json").exists(), bool(mode))
            self.assertTrue((c.private / "link" / "failed" / f"{bad}.log").exists())
            self.assertEqual(list((c.private / "work").iterdir()), [])

    def test_link_figures_are_of_a_published_corpus_and_its_own_bench(self):
        c = self.corpus(runs([""]))
        with self.assertRaisesRegex(harness.Failed, "no corpus"):
            c.link(self.tools["sim"], 1)
        c = self.recorded(("",), root="own")
        (c.private / "bin" / "meter_bench").write_text("another")
        with self.assertRaisesRegex(harness.Failed, "isn't the one pinned"):
            c.link(self.tools["sim"], 1)


class Recording(Fixture):
    def test_a_corpus_is_recorded_and_published(self):
        c = self.corpus(runs())
        self.assertTrue(self.record(c))
        self.assertEqual(stat.S_IMODE(c.private.stat().st_mode), 0o700)
        ids = {r.name: c.run_id(r) for r in c.runs}
        files = self.files(c)
        # Four runs of three files; the invariant's is refused.
        self.assertEqual(len(files), 12)
        studied = {f.parts[1] for f in files if f.parts[0] == "study"}
        replayed = {f.parts[2] for f in files if f.parts[:2] == ("replay", "test")}
        self.assertEqual(studied, {ids["dev/secretfamily/0/push-read"], ids["dev/secretfamily/2/push-read"]})
        self.assertEqual(replayed, {ids["test/secretfamily/1/push-read"], ids["test/secretfamily/3/push-read"]})
        refused = ids["dev/secretfamily/4/push-read"]
        self.assertEqual(c.done(refused)["refused"], "messages rejected as invalid")
        self.assertTrue((c.private / "failed" / f"{refused}.log").exists())
        self.assertEqual(list((c.private / "work").iterdir()), [])
        self.assertEqual(harness.leaks(c.inputs, ["secretfamily", "main's", str(TRUTH), "meter-nodes"]), [])
        kept = {p.name for p in (c.private / "raw" / "dev" / ids["dev/secretfamily/0/push-read"]).iterdir()}
        self.assertIn("meter-nodes.jsonl.zst", kept)
        self.assertNotIn(str(TRUTH), "\n".join(self.said + c.table()))
        # Again, and nothing is run or rewritten.
        before = [(c.inputs / f).stat().st_ino for f in files]
        self.assertTrue(self.record(c))
        self.assertEqual([(c.inputs / f).stat().st_ino for f in files], before)

    def test_a_run_s_truth_is_its_host_s_rows_within_its_incarnation(self):
        c = self.corpus(runs([""]))
        self.record(c)
        run = c.runs[0]
        truth = json.loads((c.private / "truth" / "dev" / f"{c.run_id(run)}.json").read_text())
        self.assertEqual(truth["competing"], [1])
        nodes = truth["nodes"]
        seed = nodes[c.node_id(run, 0, 0)]
        self.assertEqual((seed["role"], seed["first_ms"], seed["last_ms"]), ("seed", 0, 2000))
        self.assertEqual(seed["competing"], [])
        self.assertEqual([r[0] for r in seed["rows"]], [0, 1000, 2000, 3000, 4000, 5000])
        self.assertEqual(seed["rows"][1], [1000, TRUTH, 1000, None, 1000, 1000])
        # The file's clock at the sim's t_ms 0.
        self.assertEqual((seed["t0_ns"], seed["crashed"]), (500_000_000, False))
        first, second = nodes[c.node_id(run, 1, 0)], nodes[c.node_id(run, 1, 1)]
        # It crashed after its input at 1500 ms: no row past that.
        self.assertTrue(first["crashed"])
        self.assertEqual([r[0] for r in first["rows"]], [1000])
        self.assertEqual([r[0] for r in second["rows"]], [3000, 4000, 5000])
        self.assertEqual(first["competing"], [[1000, 2000]])
        mapped = json.loads((c.private / "map.json").read_text())
        self.assertEqual(mapped["nodes"][c.node_id(run, 1, 1)],
                         {"run": c.run_id(run), "host": 1, "incarnation": 1})

    def test_a_split_is_published_once_all_its_runs_are_in(self):
        c = self.corpus(runs())
        # No time to start anything: all is left.
        self.assertFalse(self.record(c, limit=0))
        self.assertEqual(self.files(c) if c.inputs.exists() else [], [])
        self.assertTrue(self.record(c))
        self.assertEqual(len(self.files(c)), 12)

    def test_what_may_pass_another_time_is_not_refused(self):
        for mode, said in (("hang", "past its limit"), ("killed", "signal 9"), ("oom", "signal 6"),
                           ("enospc", "out of memory"), ("enospc-row", "out of memory"),
                           ("silent", "competing"), ("garbled", "don't read"), ("off-grid", "whole grids")):
            c = self.corpus(runs([mode, ""]), root=mode)
            # The call goes on, the other run is recorded, and this one is
            # left to be tried again.
            self.assertFalse(self.record(c, run_limit=2), mode)
            bad, good = (c.run_id(r) for r in c.runs)
            self.assertIsNone(c.done(bad), mode)
            self.assertIsNotNone(c.done(good), mode)
            self.assertIn(said, c.attempts(bad)[0])
            self.assertNotIn(str(TRUTH), "\n".join(self.said + c.attempts(bad)))
            self.assertFalse((c.private / "failed").exists())

    def test_a_run_that_fails_again_and_again_is_stuck(self):
        c = self.corpus(runs(["killed", ""]))
        bad = c.run_id(c.runs[0])
        self.assertFalse(self.record(c))
        self.assertFalse(self.record(c))
        for _ in range(2):
            with self.assertRaisesRegex(harness.Failed, "retry.*abandon"):
                self.record(c)
            self.assertEqual(len(c.attempts(bad)), harness.MAX_ATTEMPTS)
        # The splits the stuck run isn't of are published meanwhile.
        self.assertTrue((c.private / "manifest-test.json").exists())
        self.assertFalse((c.private / "manifest-dev.json").exists())
        c.retry()
        self.assertEqual(c.attempts(bad), [])
        self.assertFalse(self.record(c))
        for _ in range(2):
            with contextlib.suppress(harness.Failed):
                self.record(c)
        c.abandon()
        self.assertEqual(c.done(bad)["refused"], "abandoned, signal 9 killed the sim")
        self.assertTrue(self.record(c))
        self.assertIn("refused, dev secretfamily: 1 of 1", "\n".join(self.said))

    def test_a_second_attempt_records(self):
        c = self.corpus(runs(["once"], ONCE=str(self.tmp / "once")))
        self.assertFalse(self.record(c, run_limit=2))
        self.assertTrue(self.record(c, run_limit=20))
        self.assertIsNotNone(c.done(c.run_id(c.runs[0])).get("files"))

    def test_a_tool_that_runs_past_the_run_s_time_is_an_attempt(self):
        Path(str(self.tools["meter_bench"]) + ".hang").touch()
        c = self.corpus(runs([""]))
        self.assertFalse(self.record(c, run_limit=2))
        self.assertIn("meter_bench capture ran past", c.attempts(c.run_id(c.runs[0]))[0])

    def test_a_call_that_keeps_failing_stops(self):
        c = self.corpus(runs(["killed"] * (harness.STOP_AFTER + 5)))
        with self.assertRaisesRegex(harness.Failed, "look at the machine"):
            c.record(self.tools, 1, free_gb=0)
        self.assertEqual(sum(bool(c.attempts(rid)) for rid in c.by_id), harness.STOP_AFTER)

    def test_a_split_with_too_many_refused_is_not_published(self):
        # One of dev's three; test's two are all in.
        for share, family, said in ((0.3, 1, "dev: 1 of 3"), (1, 0.3, "dev secretfamily: 1 of 3")):
            c = self.corpus(runs(), root=str(share), max_refused=share, max_refused_family=family)
            with self.assertRaisesRegex(harness.Failed, said):
                c.record(self.tools, 5, free_gb=0)
            self.assertFalse((c.private / "manifest-dev.json").exists())
            self.assertFalse((c.inputs / "study").exists())
        c = self.corpus(runs(), root="within", max_refused=0.34, max_refused_family=0.34)
        self.assertTrue(self.record(c))

    def test_no_more_is_recorded_once_a_split_can_t_be_published(self):
        c = self.corpus(runs(["crash"] + [""] * 5), max_refused=0.02)
        first = sorted(c.by_id, key=lambda rid: c.by_id[rid].env.get("MODE") != "crash")
        write = harness.dumps({"refused": "the sim failed", "wall": 0, "rss_kb": 0})
        harness.write(c.private / "done" / f"{first[0]}.json", write)
        with self.assertRaisesRegex(harness.Failed, "none more are recorded"):
            self.record(c)
        self.assertEqual([rid for rid in first[1:] if c.done(rid)], [])

    def test_a_split_is_published_within_the_call_s_time_or_the_next(self):
        c = self.corpus(runs([""]))
        self.assertFalse(self.record(c, publish_by=-1))
        self.assertFalse((c.private / "manifest-dev.json").exists())
        self.assertTrue(self.record(c))
        self.assertTrue((c.private / "manifest-dev.json").exists())
        # A run started at the last ends within 15 minutes of the call's start.
        self.assertLessEqual(harness.CALL_LIMIT + harness.RUN_LIMIT, 14 * 60)

    def test_a_truth_that_changed_is_not_published(self):
        c = self.corpus(runs([""]))
        self.assertFalse(self.record(c, publish_by=-1))
        truth = c.private / "truth" / "dev" / f"{c.run_id(c.runs[0])}.json"
        truth.write_text(truth.read_text().replace(str(TRUTH), "1"))
        with self.assertRaisesRegex(harness.Failed, "truth isn't the one recorded"):
            self.record(c)

    def test_a_sim_that_exits_with_an_error_is_refused(self):
        c = self.corpus(runs(["crash"]))
        self.assertTrue(self.record(c))
        self.assertEqual(c.done(c.run_id(c.runs[0]))["refused"], "the sim failed")
        self.assertNotIn(str(TRUTH), "\n".join(self.said))

    def test_a_corpus_takes_its_own_binaries_and_spec_alone(self):
        c = self.corpus(runs([""]))
        self.record(c)
        c.close()
        other = self.corpus(runs([""]), spec="another")
        with self.assertRaisesRegex(harness.Failed, "spec_sha"):
            self.record(other)
        other.close()
        self.tools["sim"].write_text(SIM + "#\n")
        with self.assertRaisesRegex(harness.Failed, "sim"):
            self.record(self.corpus(runs([""])))

    def test_one_call_at_a_time(self):
        self.corpus(runs([""]))
        with self.assertRaisesRegex(harness.Failed, "another call"):
            self.corpus(runs([""]))

    def test_the_inputs_are_not_the_private_directory_s(self):
        with self.assertRaises(harness.Failed):
            harness.Corpus(self.tmp / "p", self.tmp / "p" / "inputs", [], "spec")
        with self.assertRaises(harness.Failed):
            harness.Corpus(self.tmp / "i" / "private", self.tmp / "i", [], "spec")

    def test_ids_are_the_salt_s(self):
        a, b = self.corpus(runs([""]), root="a"), self.corpus(runs([""]), root="b")
        self.assertNotEqual(a.run_id(a.runs[0]), b.run_id(b.runs[0]))
        self.assertRegex(a.run_id(a.runs[0]), harness.RUN_ID)


class Processes(Fixture):
    def call(self, signum):
        """Records a hanging sim in a process of its own and sends it
        `signum`. Returns the sim's pid, once the call is gone."""
        pid = self.tmp / "pid"
        script = f"""
import signal, sys
sys.dont_write_bytecode = True
sys.path[:0] = [{str(Path(harness.__file__).parent)!r}, {str(Path(__file__).parent)!r}]
import corpus, harness, test_corpus
signal.signal(signal.SIGTERM, corpus.interrupt)
c = harness.Corpus({str(self.tmp / "c/private")!r}, {str(self.tmp / "c/inputs")!r},
                   test_corpus.runs(["hang"], PID={str(pid)!r}), "spec", strict=False)
c.open()
c.record({{k: v for k, v in {({k: str(v) for k, v in self.tools.items()})!r}.items()}}, 1, free_gb=0)
"""
        p = subprocess.Popen([sys.executable, "-c", script], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(p.kill)
        until = time.monotonic() + 20
        while not (pid.exists() and pid.read_text()):
            self.assertLess(time.monotonic(), until)
            time.sleep(0.02)
        sim = int(pid.read_text())
        self.addCleanup(lambda: harness.kill_group(os.getpgid(sim)) if alive(sim) else None)
        p.send_signal(signum)
        p.wait(timeout=20)
        return sim

    def test_a_call_that_is_told_to_end_takes_its_sims_with_it(self):
        sim = self.call(signal.SIGTERM)
        until = time.monotonic() + 5
        while alive(sim) and time.monotonic() < until:
            time.sleep(0.02)
        self.assertFalse(alive(sim))
        c = self.corpus(runs(["hang"]))
        # It is no attempt of the run's.
        self.assertEqual(c.attempts(c.run_id(c.runs[0])), [])

    def test_a_killed_call_s_sims_hold_its_lock(self):
        sim = self.call(signal.SIGKILL)
        self.assertTrue(alive(sim))
        with self.assertRaisesRegex(harness.Failed, "a sim a killed one left"):
            self.corpus(runs([""]))
        os.killpg(os.getpgid(sim), signal.SIGKILL)
        until = time.monotonic() + 5
        while alive(sim) and time.monotonic() < until:
            time.sleep(0.02)
        time.sleep(0.2)
        self.corpus(runs([""]))


def alive(pid):
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1][0] != "Z"
    except OSError:
        return False


class Strict(Fixture):
    def history(self):
        """A repository and its commits, oldest first, and one off them."""
        repo = self.tmp / "history"
        repo.mkdir()
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t"]

        def commit(text):
            (repo / "a").write_text(text)
            subprocess.run([*git, "add", "a"], check=True)
            subprocess.run([*git, "commit", "-qm", text], check=True)
            return harness.git(repo, "rev-parse", "HEAD")

        subprocess.run([*git, "init", "-q"], check=True)
        return repo, [commit("before"), commit("fix"), commit("after")]

    def strict(self, root, commit, repo, required, dirty=False):
        self.tools.update({"commit": commit, "dirty": dirty})
        return self.corpus(runs([""]), root=root, strict=True, repo=repo, required=required)

    def test_a_dirty_build_is_refused(self):
        repo, (_, fix, after) = self.history()
        for root, commit, dirty in (("dirty", after, True), ("unnamed", None, False)):
            c = self.strict(root, commit, repo, fix, dirty)
            with self.assertRaisesRegex(harness.Failed, "clean checkout"):
                self.record(c)
            self.assertFalse((c.private / "meta.json").exists())

    def test_binaries_without_the_required_commit_record_nothing(self):
        repo, (before, fix, after) = self.history()
        for root, commit in (("before", before), ("unknown", "0" * 40)):
            c = self.strict(root, commit, repo, fix)
            with self.assertRaisesRegex(harness.Failed, "doesn't hold"):
                self.record(c)
            self.assertFalse((c.private / "meta.json").exists())
            self.assertIsNone(c.done(c.run_id(c.runs[0])))
            c.close()
        # Nothing was pinned: binaries that hold it record there.
        for root, commit in (("before", fix), ("unknown", after)):
            self.assertTrue(self.record(self.strict(root, commit, repo, fix)))

    def test_the_required_commit_is_in_this_repository(self):
        self.assertIsNotNone(harness.git(harness.REPO, "merge-base", "--is-ancestor", harness.REQUIRED_COMMIT, "HEAD"))

    def test_a_build_is_dirty_by_what_differs_and_none_replaces_a_pinned_one(self):
        repo = self.tmp / "repo"
        (repo / "crates").mkdir(parents=True)
        (repo / "crates" / "a.rs").write_text("a")
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t"]
        for args in (["init", "-q"], ["add", "."], ["commit", "-qm", "a"]):
            subprocess.run([*git, *args], check=True)
        built = {"scenarios": self.tools["sim"], "meter_bench": self.tools["meter_bench"]}
        private = self.tmp / "private"

        def dirty():
            with contextlib.redirect_stdout(io.StringIO()):
                corpus.build(private, repo, lambda: built)
            return harness.read_json(private / "bin" / "build.json")["dirty"]

        self.assertFalse(dirty())
        (repo / "Cargo.toml").write_text("x")
        self.assertTrue(dirty())
        (private / "meta.json").write_text("{}")
        with self.assertRaisesRegex(harness.Failed, "would replace them"):
            dirty()


class Tally(Fixture):
    def test_a_tally_counts_runs_by_role_and_fill(self):
        node = {"first_ms": 0, "competing": [[40_000, 45_000]],
                "rows": [[t, 100, None, None, 70 if t < 30_000 else 69, 0] for t in range(0, 70_000, 1000)]}
        # 10-29 s filled; 30-39 and 45-60 s not.
        self.assertEqual(harness.fills(node), [20, 26])
        c = self.corpus(runs([""]))
        self.record(c)
        self.assertEqual(c.tally(), {("secretfamily", None, None): 1})
        said = "\n".join(corpus.tally_lines({("star", None, None): 2, ("star", "seed", True): 1}))
        self.assertRegex(said, r"seed +filled +1 +15 +15 +30 +15")
        with self.assertRaisesRegex(harness.Failed, "DEV"):
            self.corpus(runs(["", ""]), root="t").tally()


class Leaks(Fixture):
    def test_a_planted_leak_is_found(self):
        c = self.corpus(runs())
        self.record(c)
        words = ["secretfamily", str(TRUTH)]
        run = next(p for p in (c.inputs / "study").iterdir())
        node = next(run.iterdir())

        def stamp(*paths):
            for p in paths:
                os.utime(p, (harness.STAMP, harness.STAMP))

        def planted(plant, undo, want):
            plant()
            found = harness.leaks(c.inputs, words)
            self.assertTrue(any(want in f for f in found), (want, found))
            undo()
            stamp(c.inputs / "study", run, node)
            self.assertEqual(harness.leaks(c.inputs, words), [])

        def stamped(path, data=b""):
            def plant():
                path.parent.mkdir(exist_ok=True)
                path.write_bytes(data)
                stamp(path, path.parent, c.inputs / "study", run)

            return plant, path.unlink

        planted(*stamped(c.inputs / "truth.json"), "not study/ or replay/")
        planted(*stamped(run / "meter-nodes.jsonl.zst"), "no node's file")
        planted(*stamped(run / "secretfamily-0.ppcap.zst"), "named 'secretfamily'")
        planted(lambda: os.utime(node, (harness.STAMP + 5, harness.STAMP + 5)), lambda: None, "a time of its own")
        planted(lambda: os.utime(run), lambda: None, "a time of its own")

        original = node.read_bytes()

        def put(data):
            node.chmod(0o600)
            node.write_bytes(data)
            stamp(node)

        packed = subprocess.run(["zstd", "-cq"], input=f"x{TRUTH}x".encode(), capture_output=True).stdout
        planted(lambda: put(packed), lambda: put(original), f"holds '{TRUTH}'")
        planted(lambda: put(b"plain secretfamily"), lambda: put(original), "not a zstd stream")

        link = run / "n0123456789abcdef.ppcap.zst"
        planted(lambda: (link.symlink_to(c.private / "map.json"), stamp(run)), link.unlink, "no node's file")

        other = c.inputs / "study" / "dev-star-0"
        planted(lambda: (other.mkdir(), stamp(other, c.inputs / "study")), other.rmdir, "no run's directory")

        split = c.inputs / "replay" / "pilot"
        planted(lambda: split.mkdir(), split.rmdir, "no split's")

    def test_publishing_refuses_a_leak(self):
        c = self.corpus(runs([""]))
        (c.inputs).mkdir(parents=True)
        (c.inputs / "names.json").write_text("{}")
        with self.assertRaisesRegex(harness.Failed, "leak"):
            self.record(c)
        self.assertFalse((c.private / "manifest-dev.json").exists())


class Spec(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.runs = corpus_spec.runs()

    def test_the_runs_are_the_pinned_ones(self):
        self.assertEqual(corpus_spec.spec_sha(self.runs), corpus_spec.SPEC_SHA)
        self.assertEqual(len(self.runs), 3450)
        self.assertEqual(len({r.name for r in self.runs}), len(self.runs))
        count = collections.Counter(r.split for r in self.runs)
        self.assertEqual(count, {"dev": 690, "validation": 690, "test": 1380, "ceiling": 690})

    def test_no_two_runs_are_one_sim(self):
        sims = {(r.seed, r.exp, str(sorted(r.env.items()))) for r in self.runs}
        self.assertEqual(len(sims), len(self.runs))

    def test_every_scheduled_time_is_within_its_run(self):
        # Every family's run ends this long after its first swarm's start
        # (meter_corpus.rs's STREAM, and CAL_SECS of a star), s.
        ends = 70
        for r in self.runs:
            env, times = r.env, []
            self.assertEqual(env.get("CAL_SECS", "60"), "60", r.name)
            for group in env.get("UP_SCALE", "").split(";"):
                for step in group.partition("@")[2].split():
                    times.append(float(step.split(":")[0]))
                    # A step at the end is refused by the sim.
                    self.assertLess(times[-1], ends, (r.name, group))
            for group in env.get("COMPETE", "").split(";"):
                for upload in group.partition("@")[2].split():
                    at, length = map(float, upload.split(":"))
                    times += [at, at + length]
            if "DEPART" in env:
                _, at, window = env["DEPART"].split(":")[:3]
                times.append(float(at) + float(window))
            if "CORPUS_LATE" in env:
                times.append(float(env["CORPUS_LATE"].split(":")[1]))
            how = env.get("ARRIVALS", "t0").split(":")
            if how[0] == "event":
                times.append(float(how[2]) + float(how[3]))
            elif how[0] == "trickle" and len(how) == 2:
                # A Poisson stream's last arrival, five deviations late.
                n, rate = int(env["CAL_VIEWERS"]), float(how[1])
                times.append((n + 5 * n ** 0.5) / rate)
            self.assertTrue(all(0 <= t < ends for t in times), (r.name, times))

    def test_each_split_has_its_own_seeds(self):
        seeds = [s for v in corpus_spec.SPLITS.values() for s in v]
        self.assertEqual(len(seeds), len(set(seeds)))
        self.assertTrue(all(6001 <= s < corpus_spec.DRIVEN_SEED for s in seeds))
        for r in self.runs:
            self.assertIn(r.seed, corpus_spec.SPLITS[r.split])

    def test_every_run_is_honest_over_push_read(self):
        for r in self.runs:
            self.assertIn(r.exp, (corpus_spec.MAIN, corpus_spec.UPLINK))
            self.assertEqual((r.env["HOSTILE"], r.env["TCP"], r.env["JOB"]), ("off", "1", "1"))
            self.assertNotIn("SEED", r.env)
            self.assertNotIn("EXP", r.env)

    def test_a_quarter_of_the_single_seed_runs_are_driven_by_the_uplink_meter(self):
        single = {f for f, _ in corpus_spec.SINGLE} - set(corpus_spec.NO_UPLINK_REPEAT)
        for split in corpus_spec.SPLITS:
            main = [r for r in self.runs if r.split == split and r.exp == corpus_spec.MAIN and r.family in single]
            um = [r for r in self.runs if r.split == split and r.exp == corpus_spec.UPLINK]
            self.assertEqual(len(um), len(main) // 4)
            self.assertLessEqual({r.family for r in um}, single)

    def test_every_stack_and_bucket_has_each_family(self):
        for split in corpus_spec.SPLITS:
            for family, n in corpus_spec.counts(split):
                got = collections.Counter((r.stack, r.bucket) for r in self.runs
                                          if (r.split, r.family, r.exp) == (split, family, corpus_spec.MAIN))
                self.assertEqual(set(got), {(s, b) for s in corpus_spec.STACKS for b in corpus_spec.BUCKETS})
                self.assertEqual(sum(got.values()), n)

    def test_dev_has_every_gated_role(self):
        for split in corpus_spec.SPLITS:
            for role in corpus_spec.GATED_ROLES:
                n = sum(role in corpus_spec.ROLES[r.family] for r in self.runs if r.split == split)
                self.assertGreaterEqual(n, 64, (split, role))

    def drawn(self, r):
        """The uplink rates (Mbit/s) and stream rates a run's settings name,
        and what its falls scale to."""
        ups, kbits = [], []
        for k, v in r.env.items():
            if k in ("CAL_SEED_UP_MBIT", "CAL_VIEWER_UP_MBIT", "VIEWER_UP_MBIT", "CORPUS_SEED_UP_MBIT",
                     "CORPUS_SECOND_UP_MBIT"):
                ups += [float(x) for x in v.split(",")]
            if k == "CORPUS_KBIT":
                kbits += [int(x[:-1]) for x in v.split(",")]
        if "UP_SCALE" in r.env:
            who, times = r.env["UP_SCALE"].split("@", 1)
            factors = {float(x.split(":")[1]) for x in times.split()} - {0.0, 1.0}
            if "CAL_VIEWER_UP_MBIT" in r.env:
                bases = [float(r.env["CAL_SEED_UP_MBIT" if who == "seed" else "CAL_VIEWER_UP_MBIT"])]
            else:
                bases = []
                seeds = int(r.env["CORPUS_SECOND"].split(":")[1]) if r.env["CORPUS"] == "seed-and-relay" else 0
                for h in map(int, who.removeprefix("hosts:").split(",")):
                    if h == 0:
                        bases.append(float(r.env["CORPUS_SEED_UP_MBIT"]))
                    elif h <= seeds:
                        bases.append(float(r.env["CORPUS_SECOND_UP_MBIT"]))
                    else:
                        own = r.env["VIEWER_UP_MBIT"].split(",")
                        bases.append(float(own[(h - 1 - seeds) % len(own)]))
            ups += [round(b * f, 6) for b in bases for f in factors]
        return ups, kbits

    def test_the_held_out_rates_are_their_split_s_alone(self):
        held = {"validation": set(corpus_spec.VAL_UPS), "test": set(corpus_spec.TEST_UPS)}
        seen = collections.defaultdict(set)
        for r in self.runs:
            ups, kbits = self.drawn(r)
            for other, values in held.items():
                if other != r.split:
                    self.assertFalse(values & set(ups), (r.name, r.env))
            if r.split != "test":
                self.assertFalse(set(corpus_spec.TEST_KBIT) & set(kbits), (r.name, r.env))
            seen[r.split] |= set(ups) | {("kbit", k) for k in kbits}
        # And each is drawn in its split.
        self.assertLessEqual(held["validation"], seen["validation"])
        self.assertLessEqual(held["test"], seen["test"])
        self.assertLessEqual({("kbit", k) for k in corpus_spec.TEST_KBIT}, seen["test"])

    def disturbed(self, env):
        """A multi-swarm run's disturbance, and whether it is one of test's
        variants' own or its audience has Starlink."""
        own = "starlink" in env.get("CORPUS_ACCESS", "")
        if "UP_SCALE" in env:
            flaps = len(env["UP_SCALE"].split("@")[1].split()) > 2
            return "fall", own or flaps
        if "COMPETE" in env:
            return "compete", own or len(env["COMPETE"].split("@")[1].split()) > 1
        for key, kind, theirs in (("CHURN", "churn", ("30:3", "18:8")), ("CORPUS_LATE", "late", ("1:40", "2:45")),
                                  ("DEPART", "depart", ("40:30:10:abrupt", "60:20:15:abrupt"))):
            if key in env:
                return kind, own or env[key] in theirs
        return "none", own

    def test_the_variants_are_test_s_alone(self):
        multi = {f for f, _ in corpus_spec.MULTI}

        def shape(r):
            env = r.env
            if r.family == "chain":
                links = [x.split()[1:] for x in env["CAL_TOPOLOGY"].splitlines()]
                depth = {0: 0}
                for a, b in links:
                    depth[int(b)] = depth[int(a)] + 1
                return max(depth.values()) > 7
            if r.family == "renditions":
                return len(env["CORPUS_KBIT"].split(",")) == 3
            if r.family == "seed-and-relay":
                a, b = (int(x[:-1]) for x in env["CORPUS_KBIT"].split(","))
                return b > a and env["CORPUS_SECOND"].startswith("100:")
            if r.family == "two-streams":
                return self.disturbed(env)[1]
            if r.family == "wan-mobile":
                return "starlink" in env["CORPUS_ACCESS"]
            if r.family == "compete":
                return len(env["COMPETE"].split("@")[1].split()) > 1
            return False

        for r in self.runs:
            self.assertEqual(shape(r), r.variant, (r.name, r.env))
            if r.family in multi:
                self.assertEqual(self.disturbed(r.env)[1], r.variant, (r.name, r.env))
        self.assertEqual({r.family for r in self.runs if r.variant}, set(corpus_spec.VARIANTS))

    def test_the_multi_swarm_families_are_disturbed_in_dev_and_otherwise_in_test_s_variants(self):
        for family, _ in corpus_spec.MULTI:
            for split in corpus_spec.SPLITS:
                rs = [r for r in self.runs if (r.split, r.family) == (split, family) and not r.variant]
                kinds = collections.Counter(self.disturbed(r.env)[0] for r in rs)
                self.assertEqual(set(kinds), {"none", "fall", "compete", "churn", "late", "depart"}, (split, family))
                self.assertGreaterEqual(min(kinds.values()), 4)
                mixes = " ".join(r.env.get("CORPUS_ACCESS", "") for r in rs)
                for access in ("lte", "dsl", "fiber", "cable", "datacenter"):
                    self.assertIn(access, mixes, (split, family))
                self.assertIn("datacenter", {r.env["CORPUS_SEED_ACCESS"] for r in rs})
            variants = {self.disturbed(r.env)[0] for r in self.runs if r.family == family and r.variant}
            self.assertEqual(variants, {"fall", "compete", "churn", "late", "depart"}, family)

    def test_no_two_renditions_have_one_rate(self):
        for r in self.runs:
            if r.family == "renditions":
                rates = [int(x[:-1]) for x in r.env["CORPUS_KBIT"].split(",")]
                self.assertEqual(rates, sorted(set(rates), reverse=True), r.env)

    def test_a_run_s_phase_is_its_own_and_not_its_seed_s(self):
        for r in self.runs:
            self.assertEqual(r.env["CORPUS_PHASE_MS"], str(corpus_spec.phase(r.split, r.family, r.i)))
        for seed in corpus_spec.SPLITS["dev"]:
            self.assertGreater(len({r.env["CORPUS_PHASE_MS"] for r in self.runs if r.seed == seed}), 50)

    def test_the_pilot_is_dev_s(self):
        dev = {r.name for r in self.runs if r.split == "dev"}
        pilot = corpus_spec.pilot_runs()
        self.assertGreaterEqual(len(pilot), 20)
        self.assertEqual(len({r.name for r in pilot}), len(pilot))
        self.assertLessEqual({r.name for r in pilot}, dev)

    def test_no_flag_chooses_runs(self):
        for flag in ("--split", "--seed", "--family", "--stack"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                corpus.main(["record", flag, "dev"])

    def test_spec_says_no_run_s_name(self):
        said = "\n".join(corpus.spec_lines())
        self.assertNotIn("/push-read", said)
        self.assertIn("3450 runs", said)


class Supplement(unittest.TestCase):
    """The supplement's runs: what holds for the corpus's holds for them."""

    @classmethod
    def setUpClass(cls):
        cls.runs = supplement_spec.runs()

    test_every_scheduled_time_is_within_its_run = Spec.test_every_scheduled_time_is_within_its_run
    test_every_run_is_honest_over_push_read = Spec.test_every_run_is_honest_over_push_read
    test_the_held_out_rates_are_their_split_s_alone = Spec.test_the_held_out_rates_are_their_split_s_alone
    test_no_two_renditions_have_one_rate = Spec.test_no_two_renditions_have_one_rate
    drawn = Spec.drawn

    def test_the_runs_are_the_pinned_ones(self):
        self.assertEqual(corpus_spec.spec_sha(self.runs), supplement_spec.SPEC_SHA)
        count = collections.Counter(r.split for r in self.runs)
        self.assertEqual(count["dev"], count["validation"])
        self.assertEqual(count["dev"], count["ceiling"])
        self.assertEqual(count["test"], 2 * count["dev"])

    def test_the_corpus_s_runs_are_as_they_were(self):
        self.assertEqual(corpus_spec.spec_sha(), corpus_spec.SPEC_SHA)

    def test_no_run_is_a_sim_or_a_name_of_the_corpus_s(self):
        every = self.runs + corpus_spec.runs()
        self.assertEqual(len({supplement_spec.sim_of(r) for r in every}), len(every))
        self.assertEqual(len({r.name for r in every}), len(every))
        families = {f for f, _ in supplement_spec.SINGLE + supplement_spec.MULTI}
        self.assertFalse(families & {f for f, _ in corpus_spec.SINGLE + corpus_spec.MULTI})
        self.assertEqual(families, set(supplement_spec.BUILD))
        self.assertEqual(families, set(supplement_spec.ROLES))
        for r in self.runs:
            self.assertIn(r.seed, corpus_spec.SPLITS[r.split])

    def test_a_quarter_of_the_single_seed_runs_are_driven_by_the_uplink_meter(self):
        single = {f for f, _ in supplement_spec.SINGLE}
        for split in corpus_spec.SPLITS:
            main = [r for r in self.runs if r.split == split and r.exp == corpus_spec.MAIN and r.family in single]
            um = [r for r in self.runs if r.split == split and r.exp == corpus_spec.UPLINK]
            self.assertEqual(len(um), len(main) // 4)
            self.assertLessEqual({r.family for r in um}, single)

    def test_every_stack_and_bucket_has_each_family(self):
        for split in corpus_spec.SPLITS:
            for family, n in supplement_spec.counts(split):
                got = collections.Counter((r.stack, r.bucket) for r in self.runs
                                          if (r.split, r.family, r.exp) == (split, family, corpus_spec.MAIN))
                self.assertEqual(set(got), {(s, b) for s in corpus_spec.STACKS for b in corpus_spec.BUCKETS})
                self.assertEqual(sum(got.values()), n)

    def test_every_run_has_its_family_s_property(self):
        """What a family is for (supplement_spec.py's docs) holds of each of
        its runs in every split, held-out draws and all."""
        def kbits(env):
            return [int(x[:-1]) for x in env["CORPUS_KBIT"].split(",")]

        def further(env):
            """(further seeds, their uplink, the first rate, theirs)."""
            self.assertEqual(env["CORPUS"], "seed-and-relay")
            first, second = kbits(env)
            return int(env["CORPUS_SECOND"].split(":")[1]), float(env["CORPUS_SECOND_UP_MBIT"]), first, second

        def seed_few(env):
            self.assertEqual(env["CORPUS"], "star")
            self.assertIn(int(env["CAL_VIEWERS"]), (2, 3))

        def leaf_starved(env):
            self.assertGreaterEqual(min(kbits(env)), 4000)
            ups = [float(x) for x in env["VIEWER_UP_MBIT"].split(",")]
            starved = [u for u in ups if u < 1]
            self.assertGreater(len(starved), len(ups) / 2)
            fat = [u for u in ups if u >= 1]
            self.assertTrue(fat)
            self.assertGreaterEqual(min(fat), 20)

        def renditions_four(env):
            self.assertEqual(env["CORPUS"], "renditions")
            self.assertEqual(len(set(kbits(env))), 4)

        def streams_low(env):
            self.assertEqual(env["CORPUS"], "two-streams")
            self.assertEqual(len(kbits(env)), 2)
            self.assertLess(max(kbits(env)), 1000)

        def sar_cross(env):
            self.assertGreaterEqual(further(env)[0], 2)
            self.assertEqual(env["CORPUS_CROSS"], "1")

        def sar_low(env):
            _, up, first, second = further(env)
            self.assertLess(max(first, second), 1000)

        def sar_tight(env):
            _, up, first, second = further(env)
            self.assertEqual(env["CORPUS_SECOND_ACCESS"], "dsl")
            self.assertGreaterEqual(min(first, second), 1500)
            least = 1.2 * second / 1000
            self.assertTrue(least <= up <= max(1.4 * least, 4), (up, second))

        def sar_near(env):
            self.assertGreaterEqual(further(env)[1], 40)
            self.assertEqual((env["CORPUS_SEED_ACCESS"], env["CORPUS_SECOND_ACCESS"]), ("datacenter",) * 2)
            near = dict(x.split(":") for x in env["CORPUS_ACCESS"].split(","))
            self.assertEqual(set(near), {"datacenter", "fiber"})
            self.assertEqual(sum(map(int, near.values())), int(env["VIEWERS"]))

        def sar_big(env):
            _, up, first, second = further(env)
            self.assertGreaterEqual(min(first, second), 4000)
            self.assertGreaterEqual(up, 50)
            self.assertGreaterEqual(float(env["CORPUS_SEED_UP_MBIT"]), 40)
            self.assertGreaterEqual(int(env["VIEWERS"]), 16)

        holds = {"seed-few": seed_few, "leaf-starved": leaf_starved, "renditions-four": renditions_four,
                 "streams-low": streams_low, "sar-cross": sar_cross, "sar-low": sar_low, "sar-tight": sar_tight,
                 "sar-near": sar_near, "sar-big": sar_big}
        self.assertEqual(set(holds), set(supplement_spec.BUILD))
        for r in self.runs:
            env = r.env
            with self.subTest(run=r.name):
                holds[r.family](env)
                # And every seed's uplink carries what it seeds.
                rates = kbits(env)
                if env["CORPUS"] == "star":
                    seeded = [(env["CAL_SEED_UP_MBIT"], rates)]
                elif env["CORPUS"] == "seed-and-relay":
                    seeded = [(env["CORPUS_SEED_UP_MBIT"], rates[:1]), (env["CORPUS_SECOND_UP_MBIT"], rates[1:])]
                else:
                    seeded = [(env["CORPUS_SEED_UP_MBIT"], rates)]
                for up, own in seeded:
                    self.assertGreaterEqual(float(up) + 1e-9, 1.2 * sum(own) / 1000, env)

    def test_the_fat_viewers_of_starved_leaves_differ_by_run(self):
        for split in corpus_spec.SPLITS:
            fat = collections.Counter(
                max(float(x) for x in r.env["VIEWER_UP_MBIT"].split(","))
                for r in self.runs if (r.split, r.family) == (split, "leaf-starved"))
            self.assertGreaterEqual(len(fat), 6, (split, fat))
            self.assertLess(max(fat.values()), sum(fat.values()) / 3, (split, fat))

    def test_no_run_has_a_variant_s_shape(self):
        for r in self.runs:
            env = r.env
            self.assertFalse(r.variant)
            self.assertNotIn("starlink", env.get("CORPUS_ACCESS", "") + env.get("CORPUS_SECOND_ACCESS", ""))
            self.assertLessEqual(len(env.get("COMPETE", "@x").split("@")[1].split()), 1, r.name)
            self.assertNotIn(env.get("CHURN"), ("30:3", "18:8"))
            self.assertNotIn(env.get("CORPUS_LATE"), ("1:40", "2:45"))
            self.assertNotIn("abrupt", env.get("DEPART", ""))
            kbits = [int(x[:-1]) for x in env["CORPUS_KBIT"].split(",")]
            if env["CORPUS"] == "renditions":
                self.assertEqual(len(kbits), 4, r.name)
            if env["CORPUS"] == "seed-and-relay":
                self.assertFalse(kbits[1] > kbits[0] and env["CORPUS_SECOND"].startswith("100:"), r.name)
                seeds = int(env["CORPUS_SECOND"].split(":")[1])
                self.assertEqual("CORPUS_CROSS" in env, r.family == "sar-cross")
                if "CORPUS_CROSS" in env:
                    self.assertGreaterEqual(seeds, 2)

    def test_spec_says_no_run_s_name(self):
        said = "\n".join(corpus.spec_lines(supplement_spec))
        self.assertNotIn("/push-read", said)
        self.assertIn(f"{len(self.runs)} runs", said)

    def test_it_has_no_pilot(self):
        with contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(corpus.main(["pilot", "--supplement"]), 1)
        self.assertIn("no pilot", err.getvalue())


class Driven(Fixture):
    """The candidate-driven set's recording, beside a corpus."""

    def test_each_corpus_has_its_own_directories(self):
        top, target = self.tmp / "top", corpus.REPO / "target"
        self.assertEqual(corpus.dirs(top=top), (top, top, target / "meter-corpus", top / "link" / "bin"))
        self.assertEqual(corpus.dirs(pilot=True, top=top),
                         (top, top / "pilot", target / "meter-corpus-pilot", top / "link" / "bin"))
        self.assertEqual(corpus.dirs(supplement=True, top=top),
                         (top / "supplement", top / "supplement", target / "meter-corpus-supplement",
                          top / "link" / "bin"))
        # The driven set's link figures are its own sim's.
        self.assertEqual(corpus.dirs(driven=True, top=top), (top / "driven", top / "driven",
                                                             target / "meter-corpus-driven", top / "driven" / "bin"))
        mine = self.tmp / "mine"
        self.assertEqual(corpus.dirs(driven=True, private=mine, inputs=self.tmp / "in", top=top),
                         (mine, mine, self.tmp / "in", mine / "bin"))

    def test_the_driven_set_s_flags(self):
        for argv, said in ((["record", "--driven", "--supplement"], "not both"), (["pilot", "--driven"], "no pilot"),
                           (["tally", "--driven"], "no tally"), (["link-build", "--driven"], "no link-build"),
                           (["build", "--driven"], "takes --commit"), (["build", "--commit", "HEAD"], "takes --commit"),
                           (["record", "--driven", "--commit", "HEAD"], "takes --commit")):
            with contextlib.redirect_stderr(io.StringIO()) as err:
                self.assertEqual(corpus.main(argv), 1, argv)
            self.assertIn(said, err.getvalue(), argv)

    def test_the_driven_set_records_apart_from_the_corpus(self):
        c = self.corpus(runs(("", "")))
        self.assertTrue(self.record(c))
        c.close()

        def corpus_files():
            driven = (c.private / "driven", c.inputs.with_name("inputs-driven"))
            return {p: p.read_bytes() for p in (self.tmp / "c").rglob("*")
                    if p.is_file() and p.name != ".lock" and not any(p.is_relative_to(x) for x in driven)}

        before = corpus_files()
        _, private, _, linker = corpus.dirs(driven=True, top=c.private)
        d = harness.Corpus(private, c.inputs.with_name("inputs-driven"), driven_runs(), "driven-spec",
                           say=self.said.append, strict=False, meter=driven_spec.METER)
        d.open()
        self.addCleanup(d.close)
        self.assertTrue(d.record(self.tools, 2, free_gb=0))
        files = sorted(p.relative_to(d.inputs) for p in d.inputs.rglob("*") if p.is_file())
        self.assertEqual(len(files), 6)
        self.assertEqual({f.parts[:2] for f in files}, {("replay", "driven")})
        self.assertEqual(harness.leaks(d.inputs, ["secretfamily", str(TRUTH), driven_spec.DRIVER]), [])
        self.assertTrue((private / "manifest-driven.json").is_file())
        # Each sim drove with the driver, PUSH_READs on.
        for run in d.runs:
            raw = private / "raw" / "driven" / d.run_id(run) / f"{'a' * 16}.ppcap.zst"
            node = json.loads(subprocess.run(["zstd", "-dcq", raw], capture_output=True, check=True).stdout)
            self.assertEqual(node["exp"].split(","), [corpus_spec.MAIN, driven_spec.DRIVER])
        # Its link figures are its own sim's.
        self.assertEqual(linker, private / "bin")
        linker.mkdir()
        for name in ("sim", "meter_bench"):
            shutil.copy2(self.tools[name], linker / name)
        harness.write(linker / "build.json", harness.dumps({"commit": "x", "dirty": False}))
        self.assertTrue(d.link(corpus.tools(linker)["sim"], 2))
        self.assertTrue((private / "link-driven.json").is_file())
        self.assertEqual(corpus_files(), before)
        self.assertNotIn(str(TRUTH), "\n".join(self.said))

    def test_a_run_not_of_the_driving_meter_alone_is_refused(self):
        # A node of the uplink meter's beside the driver's, nodes of main's
        # alone, and no reading of any.
        c = self.corpus(driven_runs(("", "other-meter", "undriven", "unread")), meter=driven_spec.METER)
        self.assertTrue(self.record(c))
        markers = [c.done(c.run_id(r)) for r in c.runs]
        self.assertNotIn("refused", markers[0])
        self.assertEqual([m.get("refused") for m in markers[1:]], [f"not of the {driven_spec.METER} meter alone"] * 3)
        for run in c.runs[1:]:
            self.assertTrue((c.private / "failed" / f"{c.run_id(run)}.log").is_file())
            self.assertFalse((c.private / "staged" / "driven" / c.run_id(run)).exists())
        self.assertEqual(list(harness.read_json(c.private / "manifest-driven.json")), [c.run_id(c.runs[0])])
        self.assertIn(f"refused, driven secretfamily: 3 of 4 (not of the {driven_spec.METER} meter alone 3)",
                      "\n".join(self.said))

    def test_the_driven_set_records_with_its_driver_s_limits(self):
        with mock.patch.object(harness, "Corpus") as made, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus, "private_root", lambda: self.tmp / "top"):
            self.assertEqual(corpus.main(["status", "--driven", "--private", str(self.tmp / "p"),
                                          "--inputs", str(self.tmp / "i")]), 0)
        (private, _, runs, sha), limits = made.call_args
        self.assertEqual((private, len(runs), sha), (self.tmp / "p", 1020, driven_spec.SPEC_SHA))
        self.assertEqual(limits, {"required": driven_spec.REQUIRED_COMMIT, "meter": driven_spec.METER})

    def test_a_driven_build_is_dirty_where_the_harness_is_and_records_nothing(self):
        repo, plain, _, driver = self.history()
        _, make = self.built()
        private, mine = self.tmp / "private", repo / "hack" / "meter-corpus"
        mine.mkdir(parents=True)
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t"]

        def commit(text):
            (mine / "corpus.py").write_text(text)
            subprocess.run([*git, "add", "."], check=True)
            subprocess.run([*git, "commit", "-qm", text], check=True)

        def dirty(make=make):
            with mock.patch.object(driven_spec, "REQUIRED_COMMIT", plain), \
                    contextlib.redirect_stdout(io.StringIO()) as out:
                corpus.build_driven(private, driver, repo, make)
            built = harness.read_json(private / "bin" / "build.json")
            self.assertEqual(built["commit"], driver)
            self.assertEqual(built["dirty"], "hack/meter-corpus is dirty" in out.getvalue())
            return built["dirty"]

        def moving(at, rev):
            commit("moved")
            return make(at, rev)

        self.assertFalse(dirty())
        (mine / "corpus.py").write_text("changed")
        self.assertTrue(dirty())
        c = harness.Corpus(private, self.tmp / "inputs", driven_runs(), "driven-spec", say=self.said.append,
                           required=plain, repo=repo, meter=driven_spec.METER)
        c.open()
        self.addCleanup(c.close)
        with self.assertRaisesRegex(harness.Failed, "clean checkout"):
            c.record(corpus.tools(private / "bin"), 2, free_gb=0)
        self.assertFalse((private / "meta.json").exists())
        self.assertIsNone(c.done(c.run_id(c.runs[0])))
        commit("committed")
        self.assertFalse(dirty())
        c.check_tools(corpus.tools(private / "bin"))
        # A checkout that moved while it built is dirty too.
        self.assertTrue(dirty(moving))

    def test_spec_reads_the_walls_of_the_private_directory_it_is_given(self):
        top, rs = self.tmp / "top", driven_spec.runs()
        for d, run in ((top, rs[0]), (top / "supplement", rs[-1])):
            harness.write(d / "salt", b"s" * 32)
            name = harness.name_id(b"s" * 32, "r", driven_spec.dev_name(run))
            harness.write(d / "done" / f"{name}.json", harness.dumps({"wall": 60}))
        with mock.patch.object(corpus, "private_root", lambda: self.tmp / "elsewhere"), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(corpus.main(["spec", "--driven", "--private", str(top), "--jobs", "12"]), 0)
        self.assertIn(f"from DEV's recorded walls (2 of the {len(rs)} runs' own", out.getvalue())

    def test_recorded_walls_are_the_times_of_done_runs(self):
        c = self.corpus(runs(("", "", "crash")))
        self.record(c)
        names = [r.name for r in c.runs] + ["dev/another/0/push-read"]
        walls = harness.recorded_walls(c.private, names)
        # A refused run's sim ran too.
        self.assertEqual(set(walls), {r.name for r in c.runs})
        self.assertTrue(all(w > 0 for w in walls.values()))
        # An abandoned run has no wall.
        harness.write(c.private / "done" / f"{c.run_id(c.runs[0])}.json",
                      harness.dumps({"refused": "abandoned", "wall": 0, "rss_kb": 0}))
        self.assertNotIn(c.runs[0].name, harness.recorded_walls(c.private, names))
        self.assertEqual(harness.recorded_walls(self.tmp / "none", names), {})

    def test_the_wall_is_estimated_from_dev_s(self):
        rs = driven_spec.runs()
        again = sum(corpus_spec.competes(r.env) for r in rs)
        line, = corpus.driven_lines(rs, {driven_spec.dev_name(r): 60.0 for r in rs}, 12)
        self.assertIn(f"{(len(rs) + again) * 60 / 12 / 3600:.1f} h of sims, {len(rs)} recorded and {again} again",
                      line)
        self.assertIn(f"{len(rs)} of the {len(rs)} runs' own", line)
        # A run without a wall of its own takes its family's mean, or every
        # run's.
        one = [r for r in rs if r.family == rs[0].family]
        walls = {driven_spec.dev_name(one[0]): 7200.0, driven_spec.dev_name(rs[-1]): 3600.0}
        self.assertNotEqual(rs[-1].family, rs[0].family)
        line, = corpus.driven_lines(rs, walls, 1)
        rest = [r for r in rs if r.family not in (rs[0].family, rs[-1].family)]
        lasts = [r for r in rs if r.family == rs[-1].family]
        took = sum(2 if r.family == rs[0].family else 1 if r.family == rs[-1].family else 1.5
                   for r in rs + [r for r in rs if corpus_spec.competes(r.env)])
        self.assertTrue(one and rest and lasts)
        self.assertIn(f"{took:.1f} h of sims", line)
        self.assertIn(f"2 of the {len(rs)} runs' own", line)
        self.assertIn("no DEV run's wall", "\n".join(corpus.driven_lines(rs, {}, 12)))

    def history(self):
        """A repository whose sim takes no driver, then one in a comment
        alone, then in its flags."""
        repo = self.tmp / "history"
        (repo / "crates" / "strims-sim" / "src").mkdir(parents=True)
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t"]
        flags = 'pub const EXP_FLAGS: &[&str] = &[\n    "push-read",\n{}];\n'

        def commit(text):
            (repo / "crates" / "strims-sim" / "src" / "spec.rs").write_text(text)
            subprocess.run([*git, "add", "."], check=True)
            subprocess.run([*git, "commit", "-qm", "c"], check=True)
            return harness.git(repo, "rev-parse", "HEAD")

        subprocess.run([*git, "init", "-q"], check=True)
        return (repo, commit(flags.format("")), commit(f"/// {driven_spec.DRIVER}\n" + flags.format("")),
                commit(flags.format(f'    "{driven_spec.DRIVER}",\n')))

    def built(self):
        made = []

        def make(repo, commit):
            made.append(commit)
            return {"scenarios": self.tools["sim"], "meter_bench": self.tools["meter_bench"]}

        return made, make

    def test_a_driven_build_is_of_a_commit_whose_sim_drives(self):
        repo, plain, mention, driver = self.history()
        private = self.tmp / "private"
        made, make = self.built()
        with mock.patch.object(driven_spec, "REQUIRED_COMMIT", plain):
            for rev, said in (("nothing", "names no commit"), (plain, "has no STRIMS_SIM_EXP"),
                              (mention, "has no STRIMS_SIM_EXP")):
                with self.assertRaisesRegex(harness.Failed, said):
                    corpus.build_driven(private, rev, repo, make)
            with mock.patch.object(driven_spec, "REQUIRED_COMMIT", "0" * 40), \
                    self.assertRaisesRegex(harness.Failed, "doesn't hold"):
                corpus.build_driven(private, driver, repo, make)
            self.assertEqual(made, [])
            self.assertFalse(private.exists())
            with contextlib.redirect_stdout(io.StringIO()) as out:
                corpus.build_driven(private, "HEAD", repo, make)
            self.assertEqual(made, [driver])
            self.assertIn(f"built {driver}", out.getvalue())
            self.assertEqual(harness.read_json(private / "bin" / "build.json"), {"commit": driver, "dirty": False})
            self.assertEqual((private / "bin" / "sim").read_text(), SIM)
            # Pinned by its first run, it stays.
            (private / "meta.json").write_text("{}")
            with self.assertRaisesRegex(harness.Failed, "would replace them"):
                corpus.build_driven(private, driver, repo, make)

    def test_a_driven_build_is_in_a_worktree_of_its_commit_made_for_it(self):
        repo, _, _, driver = self.history()
        room = repo / "target" / corpus.DRIVEN_BUILD
        seen = {}

        def make(src, env, locked):
            seen.update(src=src, spec=(src / "crates" / "strims-sim" / "src" / "spec.rs").read_text(), env=env,
                        locked=locked)
            return {"scenarios": "sim"}

        def worktrees():
            return harness.git(repo, "worktree", "list", "--porcelain").count("worktree ")

        with mock.patch.dict(os.environ, {"STRIMS_SIM_EXP": "push-read"}):
            self.assertEqual(corpus.cargo_at(repo, driver, make), {"scenarios": "sim"})
        self.assertEqual(seen["src"], room / "src")
        self.assertIn(f'"{driven_spec.DRIVER}"', seen["spec"])
        self.assertEqual((seen["env"]["CARGO_TARGET_DIR"], seen["env"]["CARGO_INCREMENTAL"], seen["locked"]),
                         (str(room / "cargo"), "0", True))
        self.assertNotIn("STRIMS_SIM_EXP", seen["env"])
        self.assertFalse((room / "src").exists())
        self.assertEqual(worktrees(), 1)

        def failing(src, env, locked):
            raise harness.Failed("the build failed")

        with self.assertRaisesRegex(harness.Failed, "the build failed"):
            corpus.cargo_at(repo, driver, failing)
        self.assertFalse((room / "src").exists())
        self.assertEqual(worktrees(), 1)


class DrivenSpec(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.runs = driven_spec.runs()
        cls.corpus_runs, cls.supplement_runs = corpus_spec.runs(), supplement_spec.runs()
        cls.dev = [r for r in cls.corpus_runs + cls.supplement_runs if r.split == "dev"]

    def test_the_runs_are_the_pinned_ones(self):
        self.assertEqual(corpus_spec.spec_sha(self.runs), driven_spec.SPEC_SHA)
        self.assertEqual(len(self.runs), 1020)
        self.assertEqual({(r.split, r.exp) for r in self.runs}, {("driven", driven_spec.EXP)})
        self.assertEqual(driven_spec.EXP.split(","), [corpus_spec.MAIN, driven_spec.DRIVER])

    def test_every_dev_setting_is_driven_once(self):
        place = corpus_spec.SPLITS["dev"]
        want = sorted((r.family, r.i, r.stack, r.bucket, driven_spec.SEEDS[place.index(r.seed)], sorted(r.env.items()))
                      for r in self.dev if r.exp == corpus_spec.MAIN)
        got = sorted((r.family, r.i, r.stack, r.bucket, r.seed, sorted(r.env.items())) for r in self.runs)
        self.assertEqual(got, want)
        self.assertEqual({r.family for r in self.runs}, {r.family for r in self.dev})
        self.assertEqual({(r.family, r.stack, r.bucket) for r in self.runs},
                         {(r.family, r.stack, r.bucket) for r in self.dev})
        self.assertEqual({r.name: driven_spec.dev_name(r) for r in self.runs},
                         {f"driven/{r.family}/{r.i}/{driven_spec.EXP}": r.name for r in self.dev
                          if r.exp == corpus_spec.MAIN})

    def test_its_seeds_are_its_own(self):
        self.assertEqual({r.seed for r in self.runs}, set(driven_spec.SEEDS))
        self.assertEqual(min(driven_spec.SEEDS), corpus_spec.DRIVEN_SEED)
        self.assertFalse(set(driven_spec.SEEDS) & {s for seeds in corpus_spec.SPLITS.values() for s in seeds})

    def test_no_run_is_a_sim_or_a_name_of_the_corpus_s_or_the_supplement_s(self):
        every = self.runs + self.corpus_runs + self.supplement_runs
        self.assertEqual(len({supplement_spec.sim_of(r) for r in every}), len(every))
        self.assertEqual(len({r.name for r in every}), len(every))

    def test_the_corpus_and_the_supplement_are_as_they_were(self):
        self.assertEqual(corpus_spec.spec_sha(self.corpus_runs), corpus_spec.SPEC_SHA)
        self.assertEqual(corpus_spec.spec_sha(self.supplement_runs), supplement_spec.SPEC_SHA)

    def test_every_gated_role_has_runs_to_show_it(self):
        for role in corpus_spec.GATED_ROLES:
            self.assertGreaterEqual(sum(role in driven_spec.ROLES[r.family] for r in self.runs), 64, role)

    def test_spec_says_no_run_s_name(self):
        said = "\n".join(corpus.spec_lines(driven_spec))
        self.assertNotIn("/push-read", said)
        self.assertIn("1020 runs", said)
        self.assertIn(f"driven: seeds {driven_spec.SEEDS[0]}-{driven_spec.SEEDS[-1]}, 1020 runs", said)

    def test_the_required_commit_is_in_this_repository_and_holds_the_corpus_s(self):
        self.assertIsNotNone(harness.git(harness.REPO, "merge-base", "--is-ancestor", driven_spec.REQUIRED_COMMIT,
                                         "HEAD"))
        self.assertIsNotNone(harness.git(harness.REPO, "merge-base", "--is-ancestor", harness.REQUIRED_COMMIT,
                                         driven_spec.REQUIRED_COMMIT))

    def test_the_driver_is_read_from_the_sim_s_flags(self):
        self.assertTrue(corpus.holds_flag(harness.REPO, "HEAD", corpus_spec.MAIN))
        self.assertFalse(corpus.holds_flag(harness.REPO, "HEAD", "no-such-flag"))


if __name__ == "__main__":
    unittest.main()
