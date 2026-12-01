# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""replay_dev.py over a fake replay binary and a lake of a few fabricated
runs: the two budgets and their charge, the weights check, the programs (their
builds, their sandbox, the canary, the dry run), the corpus and what no file
of it holds, the truth's reader, the scores against score.py's definitions,
and that no command line reaches a reserved cell or seed.

  python3 hack/looped-meter/tests/test_replay_dev.py
"""

import contextlib
import io
import json
import math
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import replay_dev as rd  # noqa: E402
import sim_obs  # noqa: E402
import test_sim_obs as fx  # noqa: E402
from dev_run import Failed  # noqa: E402

# A truth no other number here is, so that a file that holds it is told.
TRUTH = 987_654_321
HAND_NET = '{"cap": 600000}\n'

# meter_bench's replay: a reading every 200 ms to the last ctx line of the
# file or of stdin, the cap the weights name (and their ramp times the
# reading's time), null where they say; a {"bad": why} refused; 1 of `main`,
# 800000 of `uplink`, no other. It logs its calls (with the STRIMS_ variables
# it saw) beside itself where it can, and at --dump-tokens writes tokens whose
# truths are --truth's.
FAKE = '''#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
flag = lambda n: a[a.index(n) + 1] if n in a else None
if a[0] != "replay":
    sys.exit("only replay")
obs, dump, truth = flag("--obs"), flag("--dump-tokens"), flag("--truth")
meter = flag("--meters")
weights = meter.split("looped:")[-1]
try:
    with open(__file__ + ".log", "a") as f:
        f.write(json.dumps({"args": a, "strims": [k for k in os.environ if k.startswith("STRIMS_")]}) + "\\n")
except OSError:
    pass
programs = {"main": 1.0, "uplink": 800000.0}
net = {}
cap = programs.get(meter)
if cap is None and weights == meter:
    sys.exit(f"no meter {meter}")
if cap is None:
    try:
        net = json.load(open(weights))
    except ValueError as e:
        sys.exit(f"Error: {weights}: {e}")
    if "bad" in net:
        sys.exit(f"Error: {weights}: {net['bad']}")
    if "die" in net:
        os.kill(os.getpid(), 9)
    if net.get("crash") and "check-" not in (obs or ""):
        sys.exit("Error: it crashed")
    cap = net.get("cap", 1.0)
out = []
for line in open(obs) if obs else sys.stdin:
    o = json.loads(line)
    if o["o"] == "ctx" and o["t"] % 200000 == 0:
        c = cap + net.get("ramp", 0) * o["t"]
        if o["t"] < net.get("null_before", 0):
            c = None
        out.append({"ev": "m", "t": o["t"], "meter": "looped:w", "cap": c})
print("\\n".join(json.dumps(m) for m in out))
if dump:
    caps = [json.loads(l)["cap"] for l in open(truth)]
    os.makedirs(dump, exist_ok=True)
    open(dump + "/tokens.bin", "wb").write(b"x")
    open(dump + "/schema.json", "w").write("{}")
    with open(dump + "/tokens.jsonl", "w") as f:
        for m in out:
            f.write(json.dumps({"t": m["t"], "n": 1, "numeric": 0, "categorical": 8, "truth": caps[0] if caps else None}) + "\\n")
'''

COMMIT = "c" * 40
CANARY = '{"cap": 700000}\n'


def sandboxes():
    try:
        return subprocess.run([*rd.sandbox("/bin/true")], capture_output=True).returncode == 0
    except OSError:
        return False


SANDBOX = sandboxes()
if not SANDBOX:
    print(f"SKIPPED: the programs' and their builds' tests: no {rd.BWRAP} or {rd.PRLIMIT}, or it may not make a namespace", file=sys.stderr)
needs_sandbox = unittest.skipUnless(SANDBOX, "no bwrap, or it may not make a namespace")


class FakeCandidates:
    """The benches of commits: one, COMMIT's, at `path`, which `rebuilt` (or
    it) is built again as."""

    def __init__(self, path):
        self.path, self.commit, self.asked, self.remade, self.rebuilt = str(path), COMMIT, [], [], None

    def again(self, commit, sha, limit):
        self.remade.append((commit, sha))
        if (got := self.rebuilt or rd.file_sha(self.path)) != sha:
            raise Failed(f"{commit[:12]} built from nothing is {got[:12]}")

    def build(self, rev, limit):
        self.asked.append((rev, limit))
        if not self.commit.startswith(rev):
            raise Failed(f"{rev} names no commit here")
        return self.commit, self.path, rd.file_sha(self.path)


CELLS = {
    "star-7-10": ("star", ((0, "10"),)),
    "halve-7-10": ("halve", ((0, "10"), (30, "5"))),
}
PATCH = {
    "CELLS": CELLS,
    "STACKS": ("tcp",),
    "BUCKETS": ("off", "profiles"),
    "SPLITS": {"dev": (1,), "validation": (5,)},
    "FREE_GB": 0,
    "KNOWN": {},
    "MIN_RUNS": 1,
}


def run_rows(name):
    """A run of a fabricated lake: the fixture's lines over 60 s, a truth of
    1 sample a second, halving at 30 s in the halving cells."""
    run = fx.fixture()
    halve = name.startswith("halve")
    meter = [[400, None, 1_250_000, None, None, 1, 0, 0]]
    for s in range(1, 70):
        avail = TRUTH // (2 if halve and s > 30 else 1)
        meter.append([s * 1000, 500_000, avail, None if s == 12 else 700_000, 5, 2, 1, 9])
    run["meter"] = meter
    # The budget's lowering (cut="lowered") without a cut of the copy window.
    run["windows"] = [[*w[:4], 0, w[5]] for w in run["windows"]]
    # A push of a unit a second, to one viewer or both, in a message.
    n = len(run["sends"])
    ends = {w[0]: w[1] + w[2] for w in run["writes"]}
    for s in range(2, 61):
        for peer in ((1, 2) if s % 2 else (1,)):
            run["sends"].append(fx.send(n, 64 * s, s * 1000, peer=peer))
            run["writes"].append(fx.write(ends[peer], 107, s * 1_000_000, peer=peer))
            ends[peer] += 107
            n += 1
    return run


# Every cell the harness or its reserve names, and what a name or its facts
# are made of.
REAL_CELLS = (*rd.CELLS, *rd.RESERVED_CELLS)
REAL_CORPUS = dict(rd.CELLS)
REAL_MIN_RUNS = rd.MIN_RUNS
NAMED = re.compile(r"(?:^|[^0-9a-z])(?:star|halve|mesh6|jitter|limited|thin|wan)-[0-9a-z]|-s\d+(?![0-9a-z])|[0-9]\s?[mM]bit")
KEYS = re.compile(r'"(?:name|cell|family|seed|rates|rate_mbit|nominal|truth|avail\w*|e10|e50|e90|abs_e50|in25)"\s*:(?!\s*null)')
DECIMAL = re.compile(r"-?\d+\.\d+(?:e-?\d+)?")
# What the harness's own tables may hold: the groups' kinds and labels, and
# the medians over runs.
TABLES = {"summary.json", "tables.txt", "replay-ledger.jsonl", "stdout.txt"}


def walked(o):
    """Every (container, the numbers in it but its nested ones)."""
    if isinstance(o, dict):
        yield o, [v for v in o.values() if isinstance(v, (int, float)) and not isinstance(v, bool)]
        for v in o.values():
            yield from walked(v)
    elif isinstance(o, list):
        yield o, [v for v in o if isinstance(v, (int, float)) and not isinstance(v, bool)]
        for v in o:
            yield from walked(v)


def leaks(root, ids, errors, runs):
    """What the files under `root` say of their runs that they may not:
    [(file, why), ...]. `ids` the runs' ids, `errors` each run's scores whole,
    `runs` how many runs a split has."""
    found, schemas = [], set()
    for path in sorted(Path(root).rglob("*")):
        rel = str(path.relative_to(root))
        if NAMED.search(rel) or any(c in rel for c in REAL_CELLS):
            found.append((rel, "a name"))
        # The weights and their writer are the weights' writer's own.
        if not path.is_file() or path.name in ("weights.json", "write_weights.py"):
            continue
        data = path.read_bytes()
        if any(c.encode() in data for c in REAL_CELLS):
            found.append((rel, "a cell"))
        if path.suffix == ".bin":
            continue
        text = data.decode(errors="replace")
        table = path.name in TABLES
        if path.name == "schema.json":
            # The tokens' schema, whose fields have names, is one for all runs.
            schemas.add(text)
            if len(schemas) > 1:
                found.append((rel, "a schema of its own"))
        if NAMED.search(text):
            found.append((rel, "a name's parts"))
        if not table and path.name != "schema.json" and KEYS.search(text):
            found.append((rel, "a fact"))
        facts = path.name == "facts.json" or path.suffix == ".json" and path.parent.name in rd.SPLITS
        if facts and set(json.loads(text)) != {"split", "stack", "bucket", "links", "units", "secs"}:
            found.append((rel, "facts"))
        if path.parent.name == "readings":
            for m in map(json.loads, text.splitlines()):
                if not all(re.fullmatch(r"ev|t|meter|cap|out\d+", k) for k in m) or m["ev"] != "m":
                    found.append((rel, "a reading's facts"))
                    break
        if path.suffix == ".jsonl" and not table:
            continue
        lines = text.splitlines()
        if any(i in x for x in lines for i in ids if DECIMAL.search(x.replace(i, ""))):
            found.append((rel, "an id beside a number"))
        for x in DECIMAL.findall(text):
            if len(x.split(".")[1]) > rd.PLACES and any(abs(float(x) - e) < 1e-9 for e in errors):
                found.append((rel, "a run's score"))
                break
        if path.suffix == ".json":
            for o, numbers in walked(json.loads(text)):
                keys = list(o) if isinstance(o, dict) else [v for v in o if isinstance(v, str)]
                inside = any(isinstance(v, (dict, list)) and any(n for _, n in walked(v)) for v in (o.values() if isinstance(o, dict) else ()))
                if any(k in ids for k in keys) and (numbers or inside):
                    found.append((rel, "an id with a number"))
                if isinstance(o, list) and len(numbers) >= runs:
                    found.append((rel, "a number a run"))
                if isinstance(o, dict) and len(numbers) >= runs and any(abs(n - e) < 1e-9 for n in numbers for e in errors):
                    found.append((rel, "a number a run"))
    return found


def lake(sql, **params):
    if "stored_cell AS cell" in sql and "list_contains" not in sql:
        # The jobs.
        out = []
        for split in rd.SPLITS:
            for i in rd.runs(split, b"").values():
                rtc = "off" if i.stack == "tcp" else i.stack
                out.append({"k": i.name, "src": "src", "cell": i.cell, "seed": i.seed, "rtc": rtc, "burst": i.bucket})
        return out
    return [dict(run_rows(k), k=k) for k in params["ks"]]


class Case(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.state, self.work = self.tmp / "state", self.tmp / "work"
        self.fake = self.tmp / "meter_bench"
        self.fake.write_text(FAKE)
        self.fake.chmod(0o755)
        hand = self.tmp / "looped.json"
        hand.write_text(HAND_NET)
        canary = self.tmp / "looped2.json"
        canary.write_text(CANARY)
        # The frozen bench, which `corpus` keeps, and a candidate's.
        self.frozen = self.state / "frozen-bench" / "meter_bench"
        self.program = self.tmp / "cand_bench"
        self.program.write_text(FAKE + "# a candidate\n")
        self.program.chmod(0o755)
        self.candidates = FakeCandidates(self.program)
        for k, v in {**PATCH, "HAND": hand, "CANARY": canary, "CANARY_SHA": rd.sha256(CANARY.encode())}.items():
            p = mock.patch.object(rd, k, v)
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(sim_obs, "lake", lake)
        p.start()
        self.addCleanup(p.stop)
        self.weights = self.tmp / "src" / "w.json"
        self.weights.parent.mkdir()
        self.weights.write_text('{"cap": 900000}\n')
        self.db = self.tmp / "db"
        self.db.mkdir()
        env = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(env)))

    def harness(self, out=None):
        bench = rd.dev_run.Bench(rd.REPO)
        bench.path = str(self.fake)
        bench.build = lambda limit: bench.path
        return rd.Harness(
            state=self.state, work=self.work, bench=bench, out=out or io.StringIO(), workers=0, candidates=self.candidates
        )

    def cli(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stderr(err):
            code = rd.main(list(argv), harness=self.harness(out))
        return code, out.getvalue(), err.getvalue()

    def infos(self, split):
        return rd.runs(split, rd.load_salt(self.state / "replay-truth"))

    def rid(self, name):
        """The id of the run named so."""
        (run,) = [r for split in rd.SPLITS for r, i in self.infos(split).items() if i.name == name]
        return run

    def at(self, what, name):
        """A named run's file: its obs, facts, truth, study or readings."""
        split, run = "dev" if name.endswith("s1") else "validation", self.rid(name)
        return {
            "obs": self.work / "obs" / split / f"{run}.jsonl",
            "facts": self.work / "obs" / split / f"{run}.json",
            "truth": self.state / "replay-truth" / split / f"{run}.json",
            "study": self.work / "study" / run,
            "readings": self.work / "runs" / "dev-01" / "readings" / f"{run}.jsonl",
        }[what]

    def corpus(self):
        code, out, err = self.cli("corpus", "--db", str(self.db))
        self.assertEqual((code, err), (0, ""))
        return out

    def calls(self):
        """This checkout's bench's calls and the frozen one's."""
        logs = [Path(f"{x}.log") for x in (self.fake, self.frozen)]
        return [json.loads(x) for log in logs if log.exists() for x in log.read_text().splitlines()]

    def change(self, path, text):
        """Replaces a bench's script."""
        path.chmod(0o755)
        path.write_text(text)

    def ledger(self):
        return rd.Ledger(self.state / "replay-ledger.jsonl").entries()

    def fill(self, n):
        """A ledger of n DEV runs that were killed outright."""
        self.state.mkdir(parents=True, exist_ok=True)
        with open(self.state / "replay-ledger.jsonl", "a") as f:
            for i in range(1, n + 1):
                f.write(json.dumps({"n": i, "id": f"dev-{i:02d}", "kind": "dev", "status": "started", "time": "t", "note": ""}) + "\n")

    def run_dev(self):
        return self.cli("run", "--weights", str(self.weights), "--note", "a change")

    def run_program(self, *more, meter="uplink", note="a change"):
        return self.cli("run", meter, "--commit", COMMIT[:9], "--note", note, *more)


class RealNames(unittest.TestCase):
    def test_the_corpus_is_2624_runs_of_41_cells_at_seeds_1_to_8(self):
        every = rd.everything(b"s")
        sizes = len(rd.CELLS), len(every), len(rd.runs("dev", b"s")), len(rd.runs("validation", b"s"))
        self.assertEqual(sizes, (41, 2624, 1312, 1312))
        self.assertEqual(len({i.name for i in every.values()}), 2624)
        self.assertEqual(sorted({i.seed for i in every.values()}), list(range(1, 9)))
        self.assertFalse(set(rd.CELLS) & set(rd.RESERVED_CELLS))
        self.assertEqual({i.seed for i in rd.runs("dev", b"s").values()}, {1, 2, 3, 4})
        rates = {r for i in every.values() for _, r in i.rates}
        self.assertEqual(rates, {"3", "4", "5", "6", "7", "8", "9", "10", "12", "14", "17", "20", "25", "30", "varying"})


class Names(Case):
    def test_the_corpus_lists_are_the_splits_and_none_is_reserved(self):
        every = rd.everything(b"s")
        self.assertEqual(len(every), 8)
        self.assertEqual({i.seed for i in every.values()}, {1, 5})

    def test_no_run_of_a_reserved_cell_or_seed_is_listed(self):
        for cells, splits in (({"star-3-5": ("star", ((0, "5"),))}, rd.SPLITS), (rd.CELLS, {"dev": (9,)}),
                              ({"thin-15-10": ("thin", ((0, "10"),))}, rd.SPLITS)):
            with mock.patch.multiple(rd, CELLS=cells, SPLITS=splits), self.assertRaises(Failed):
                rd.runs("dev", b"s")

    def test_ids_are_a_salts_and_say_nothing(self):
        a, b = rd.runs("dev", b"one"), rd.runs("dev", b"two")
        self.assertEqual({i.name for i in a.values()}, {i.name for i in b.values()})
        self.assertFalse(set(a) & set(b))
        for run, i in a.items():
            self.assertRegex(run, r"^r[0-9a-f]{16}$")
            self.assertEqual(i.id, run)
        self.assertEqual(list(a), sorted(a))
        # In the ids' order, which isn't the names'.
        with mock.patch.object(rd, "CELLS", {f"star-7-{r}": ("star", ((0, str(r)),)) for r in range(1, 9)}):
            many = rd.runs("dev", b"one")
            self.assertEqual(list(many), sorted(many))
            self.assertNotEqual([i.name for i in many.values()], sorted(i.name for i in many.values()))

    def test_the_salt_is_made_once_and_lies_with_the_truth(self):
        self.corpus()
        salt = (self.state / "replay-truth/salt").read_bytes()
        self.assertEqual(len(salt), 32)
        mapped = json.loads((self.state / "replay-truth/map.json").read_text())
        self.assertEqual(sorted(mapped.values()), sorted(i.name for split in rd.SPLITS for i in self.infos(split).values()))
        self.corpus()
        self.assertEqual((self.state / "replay-truth/salt").read_bytes(), salt)
        for path in self.work.rglob("*"):
            if path.is_file():
                self.assertNotIn(salt, path.read_bytes())

    def test_each_corpus_has_a_salt_of_its_own(self):
        self.corpus()
        first = (self.state / "replay-truth/salt").read_bytes()
        shutil.rmtree(self.state / "replay-truth")
        shutil.rmtree(self.work)
        self.corpus()
        self.assertNotEqual((self.state / "replay-truth/salt").read_bytes(), first)

    def test_no_argument_reaches_a_reserved_cell_seed_or_the_truth(self):
        self.corpus()
        reserved = [*rd.RESERVED_CELLS, "s9", "s101"]
        for argv in (["run", "w", "--note", "x", "--cell", "star-3-5"], ["run", "w", "--seed", "9"], ["corpus", "--cells", "star-3-5"],
                     ["corpus", "--seeds", "9"], ["corpus", "--where", "true"], ["validate", "w", "--split", "test"],
                     ["validate", "w", "--seed", "9"], ["truth"], ["run", "w", "--note", "x", "--truth", "y"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                rd.main(argv, harness=self.harness())
        for split in rd.SPLITS:
            truth = rd.Truth(self.state / "replay-truth", split)
            salt = rd.load_salt(self.state / "replay-truth")
            other = [rd.Run("test", "star-7-10", "tcp", "off", s, salt).id for s in (9, 101)] + ["r" + "0" * 16]
            for name in (*(f"{c}-tcp-off-s1" for c in rd.RESERVED_CELLS), "star-7-10-tcp-off-s1", "../dev/x", "manifest", "salt",
                         self.rid("halve-7-10-tcp-off-s5") if split == "dev" else self.rid("halve-7-10-tcp-off-s1"), *other):
                with self.assertRaises(Failed):
                    truth.read(name)
        for name in (*reserved, "seed 9"):
            self.assertFalse(list(self.state.rglob(f"*{name}*")))

    def test_the_lake_is_asked_for_the_corpus_alone(self):
        asked = []
        real = sim_obs.lake
        with mock.patch.object(sim_obs, "lake", lambda sql, **p: asked.append(sql) or real(sql, **p)):
            self.corpus()
        jobs = asked[0]
        self.assertIn(f"commit = '{rd.CORPUS_COMMIT}'", jobs)
        self.assertIn("stored_cell IN ('star-7-10', 'halve-7-10')", jobs)
        self.assertIn("seed IN (1, 5)", jobs)
        self.assertIn("env['STRIMS_SIM_HOSTILE'] = 'off'", jobs)
        for c in rd.RESERVED_CELLS:
            self.assertNotIn(c, " ".join(asked))

    def test_a_lake_of_other_runs_is_refused(self):
        def with_extra(sql, **params):
            rows = lake(sql, **params)
            if "list_contains" not in sql:
                rows.append({**rows[0], "cell": "star-3-5", "k": "x"})
            return rows

        def with_two(sql, **params):
            rows = lake(sql, **params)
            return rows + [rows[0]] if "list_contains" not in sql else rows

        def lacking(sql, **params):
            rows = lake(sql, **params)
            return rows[1:] if "list_contains" not in sql else rows

        for bad, why in ((with_extra, "star-3-5-tcp-off-s1 isn't the corpus's"), (with_two, "two runs"), (lacking, "lacks 1 of")):
            with mock.patch.object(sim_obs, "lake", bad):
                code, _, err = self.cli("corpus", "--db", str(self.db))
            self.assertEqual(code, 1)
            self.assertIn(why, err)


class Corpus(Case):
    def test_the_files_are_made_once(self):
        out = self.corpus()
        self.assertIn("dev: 4 runs, seeds 1-1", out)
        for split, seed in (("dev", 1), ("validation", 5)):
            self.assertEqual({p.stem for p in (self.work / "obs" / split).glob("*.jsonl")}, set(self.infos(split)))
            self.assertEqual({i.name for i in self.infos(split).values()},
                             {f"{c}-tcp-{b}-s{seed}" for c in CELLS for b in ("off", "profiles")})
        facts = json.loads(self.at("facts", "halve-7-10-tcp-off-s1").read_text())
        self.assertEqual(set(facts), {"split", "stack", "bucket", "links", "units", "secs"})
        self.assertEqual((facts["split"], facts["stack"], facts["bucket"], facts["links"], facts["secs"]), ("dev", "tcp", "off", 2, 60))
        self.assertEqual(sum(facts["units"].values()), 61)
        self.assertEqual((facts["units"]["0-1"], facts["units"]["2"]), (32, 29))
        lines = [json.loads(x) for x in self.at("obs", "star-7-10-tcp-off-s1").read_text().splitlines()]
        self.assertEqual(lines[0]["o"], "links")
        self.assertEqual((lines[-1]["o"], lines[-1]["t"]), ("ctx", 60_000_000))
        cuts = {o["t"]: o["cut"] for o in lines if o["o"] == "ctx"}
        self.assertEqual((cuts[700_000], cuts[800_000], cuts[60_000_000]), (False, True, True))
        hand_calls = [c for c in self.calls() if "looped:" in " ".join(c["args"])]
        self.assertEqual(len(hand_calls), 8)
        self.assertEqual(len(self.calls()), 12)  # 8 hand readings, 4 dumps
        for split in rd.SPLITS:
            self.assertEqual({p.stat().st_mtime for p in (self.work / "obs" / split).iterdir()}, {0.0})
        before = {p: p.stat().st_mtime_ns for p in self.work.rglob("*") if p.is_file()}
        self.corpus()
        self.assertEqual(len(self.calls()), 12)
        self.assertEqual({p: p.stat().st_mtime_ns for p in self.work.rglob("*") if p.is_file() and p.name != "study.json"},
                         {p: t for p, t in before.items() if p.name != "study.json"})

    def test_the_context_of_over_and_under(self):
        run = run_rows("star-7-10-tcp-off-s1")
        lines, wrote, checks = rd.observations(run)
        self.assertEqual(json.loads(lines[-1])["t"], 60_000_000)
        taken = [json.loads(x) for x in lines if '"taken"' in x]
        # Every byte the writes took, in the second to the one they were taken.
        by_second = {}
        for o in taken:
            by_second[math.ceil(o["t"] / 1e6)] = by_second.get(math.ceil(o["t"] / 1e6), 0) + o["bytes"]
        self.assertEqual(wrote, by_second)
        self.assertEqual(list(wrote), list(range(1, 60)))
        self.assertEqual(sum(wrote.values()), sum(w[2] for w in run["writes"] if w[4] < 60_000_000))
        self.assertEqual([c[0] for c in checks], list(range(61)))
        self.assertEqual([checks[0][3], checks[1][3], checks[60][3]], [0, 2, 2])
        # The copies of the seed's windows at 600 and 800 ms, then 2.
        self.assertEqual([checks[0][1], checks[1][1], checks[60][1]], [1, 2, 2])
        # 8 units of 32 KiB a second, at 1.25 of it.
        self.assertEqual(checks[30][2], 8 * 32768 * 1.25)

    def test_the_hand_nets_reading_is_the_last_at_or_before_the_sample(self):
        rd.HAND.write_text('{"cap": 0, "ramp": 1}\n')
        self.corpus()
        rows = json.loads(self.at("truth", "star-7-10-tcp-off-s1").read_text())["rows"]
        self.assertEqual([(r[0], r[5]) for r in rows[:3]], [(10_000, 10_000_000), (11_000, 11_000_000), (12_000, 12_000_000)])
        run = run_rows("star-7-10-tcp-off-s1")
        hand = [(t, float(t)) for t in range(0, 60_000_001, 200_000)]
        run["meter"] = [[10_100, 1, 2, 3, 0, 1, 0, 0]]
        self.assertEqual(rd.truth_of_run(run, hand, {}, [], 0)["rows"], [[10_100, 2, 1, 3, 1, 10_000_000.0]])

    def test_sends_without_a_message_are_counted(self):
        with mock.patch.object(sim_obs, "tally", lambda run: {"unplaced": 3, **dict.fromkeys(sim_obs.WRONG, 0)}):
            out = self.corpus()
        self.assertIn("sends without a message: 24;", out)
        self.assertEqual(self.harness().manifest()["unplaced"], 24)

    def test_a_run_whose_frames_are_out_of_place_fails_the_call(self):
        # The fixture's messages as a stream's writes: an announcement, an
        # exchange, and a frame handed over ahead of its send's ms.
        bad = lambda name, real=run_rows: {**real(name), "env": {**real(name)["env"], "STRIMS_SIM_RTC": "off"}}  # noqa: E731
        self.assertEqual(sim_obs.wrong(sim_obs.tally(run_rows("x"))), [])
        self.assertEqual(sim_obs.tally(bad("x"))["over"], 3)
        real = lake
        with mock.patch.object(sim_obs, "lake", lambda sql, **p: [
                dict(bad(r["k"]), k=r["k"]) if r.get("k") == "star-7-10-tcp-off-s1" and "writes" in r else r for r in real(sql, **p)]):
            code, _, err = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 1)
        self.assertRegex(err, r"r[0-9a-f]{16}: its frames aren't where its lines put them \(3 stretches with over 256 bytes of no frame")
        self.assertNotRegex(err, NAMED)
        self.assertFalse((self.state / "replay-truth/manifest.json").exists())
        for kind in ("obs", "truth"):
            self.assertFalse(self.at(kind, "star-7-10-tcp-off-s1").exists(), kind)
        # Each count alone fails it, when lines alone are made again too.
        self.corpus()
        for k in sim_obs.WRONG:
            self.at("obs", "star-7-10-tcp-off-s1").unlink(missing_ok=True)
            (self.at("study", "star-7-10-tcp-off-s1") / "obs.jsonl").unlink(missing_ok=True)
            tally = {"unplaced": 0, **dict.fromkeys(sim_obs.WRONG, 0), k: 1}
            with mock.patch.object(sim_obs, "tally", lambda run, t=tally: t):
                code, _, err = self.cli("corpus", "--db", str(self.db))
            self.assertEqual(code, 1, k)
            self.assertIn(f"aren't where its lines put them (1 {sim_obs.WRONG[k]})", err)
            self.assertFalse(self.at("obs", "star-7-10-tcp-off-s1").exists(), k)

    def test_no_truth_lies_beside_the_lines(self):
        self.corpus()
        held = self.at("truth", "star-7-10-tcp-off-s1").read_text()
        self.assertIn(str(TRUTH), held)
        for path in self.work.rglob("*"):
            if path.is_file():
                text = path.read_text(errors="replace")
                self.assertNotIn(str(TRUTH), text, path)
                self.assertNotIn(str(TRUTH // 2), text, path)
                self.assertNotIn("avail", text, path)
        for line in (self.at("study", "star-7-10-tcp-off-s1") / "tokens.jsonl").read_text().splitlines():
            self.assertIsNone(json.loads(line)["truth"])
        self.assertEqual(sorted(p.name for p in (self.work / "study").iterdir() if p.is_dir()),
                         sorted(self.infos("dev")))
        self.assertTrue((self.at("study", "star-7-10-tcp-off-s1") / "obs.jsonl").samefile(
            self.at("obs", "star-7-10-tcp-off-s1")))
        self.assertFalse(os.access(self.state / "replay-truth" / "manifest.json", os.W_OK) and os.geteuid() != 0)

    def test_a_dump_with_a_truth_fails(self):
        self.fake.write_text(FAKE.replace("caps[0] if caps else None", "7"))
        code, _, err = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 1)
        self.assertIn("a token dump with a truth", err)
        self.assertFalse([p for p in (self.work / "study").iterdir() if p.is_dir()])

    def test_a_rebuilt_bench_dumps_the_tokens_again(self):
        self.corpus()
        n = len(self.calls())
        self.fake.write_text(FAKE + "# rebuilt\n")
        code, out, _ = self.cli("corpus")
        self.assertEqual(code, 0)
        self.assertIn("another bench's", out)
        self.assertEqual(len(self.calls()), n + 4)

    def test_another_checkout_links_the_files_and_remakes_no_truth(self):
        self.corpus()
        truth = {p: p.stat().st_mtime_ns for p in (self.state / "replay-truth").rglob("*")}
        siblings = self.tmp / "other" / "target" / "looped-meter" / "replay-dev"
        siblings.parent.mkdir(parents=True)
        self.work.rename(siblings)
        listed = f"worktree {self.tmp / 'other'}\nHEAD x\n\nworktree {self.tmp / 'third'}\n"
        with mock.patch.object(rd.dev_run, "git", lambda repo, *a: listed if a[0] == "worktree" else "x"):
            code, out, err = self.cli("corpus")
        self.assertEqual((code, err), (0, ""))
        self.assertIn("8 runs linked from study/ or another checkout", out)
        self.assertTrue(self.at("obs", "star-7-10-tcp-off-s1").samefile(siblings / self.at("obs", "star-7-10-tcp-off-s1").relative_to(self.work)))
        self.assertEqual({p: p.stat().st_mtime_ns for p in (self.state / "replay-truth").rglob("*")}, truth)

    def test_a_changed_file_of_another_checkout_isnt_taken(self):
        self.corpus()
        other = self.tmp / "other" / "target" / "looped-meter" / "replay-dev"
        other.parent.mkdir(parents=True)
        self.work.rename(other)
        p = other / self.at("obs", "star-7-10-tcp-off-s1").relative_to(self.work)
        p.chmod(0o644)
        p.write_text(p.read_text().replace('"seed"', '"relay"', 1))
        listed = f"worktree {self.tmp / 'other'}\n"
        with mock.patch.object(rd.dev_run, "git", lambda repo, *a: listed if a[0] == "worktree" else "x"):
            code, _, err = self.cli("corpus")
        self.assertEqual(code, 1)
        self.assertIn("1 of the 8 runs are missing", err)
        self.assertIn("--db names the lake", err)

    def test_the_files_are_written_in_the_ids_order_every_copy_before_any_replaces(self):
        seen = []
        copyfile, replace = rd.shutil.copyfile, rd.os.replace
        with mock.patch.object(rd.shutil, "copyfile", lambda a, b: seen.append(("copy", a.name)) or copyfile(a, b)), \
                mock.patch.object(rd.os, "replace", lambda a, b: seen.append(("replace", Path(b).name)) or replace(a, b)):
            self.corpus()
        runs = list(rd.everything(rd.load_salt(self.state / "replay-truth")))
        files = [f"{r}.{ext}" for r in runs for ext in ("jsonl", "json")]
        first = seen.index(("copy", files[0]))
        settled = seen[first : first + 2 * len(files)]
        self.assertEqual(settled, [("copy", f) for f in files] + [("replace", f) for f in files])
        # A settled corpus isn't written again.
        with mock.patch.object(rd.shutil, "copyfile", side_effect=AssertionError):
            self.corpus()

    def test_only_what_isnt_settled_is_and_study_follows_it(self):
        self.corpus()
        obs = self.at("obs", "star-7-10-tcp-off-s1")
        os.utime(obs, (5, 5))
        ino = {p: p.stat().st_ino for p in (self.work / "obs").rglob("r*")}
        seen = []
        copyfile = rd.shutil.copyfile
        with mock.patch.object(rd.shutil, "copyfile", lambda a, b: seen.append(a.name) or copyfile(a, b)):
            self.corpus()
        self.assertEqual(seen, [obs.name])
        moved = {p for p, n in ino.items() if p.stat().st_ino != n}
        self.assertEqual(moved, {obs})
        self.assertEqual(obs.stat().st_mtime, 0)
        self.assertTrue((self.at("study", "star-7-10-tcp-off-s1") / "obs.jsonl").samefile(obs))

    def test_nothing_to_do_writes_nothing_and_needs_no_room(self):
        self.corpus()

        def state():
            return {p: (p.stat().st_ino, p.stat().st_ctime_ns, p.stat().st_mtime_ns, p.stat().st_size)
                    for p in [*self.work.rglob("*"), *(self.state / "replay-truth").rglob("*")]}

        before = state()
        with mock.patch.object(rd, "FREE_GB", 10**9):
            code, _, err = self.cli("corpus")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(state(), before)
        # With something to make, or dump, it needs room.
        self.at("obs", "star-7-10-tcp-off-s5").unlink()
        with mock.patch.object(rd, "FREE_GB", 10**9):
            code, _, err = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 1)
        self.assertIn("GB free", err)
        self.corpus()
        self.at("study", "star-7-10-tcp-off-s1").joinpath("tokens.bin").unlink()
        with mock.patch.object(rd, "FREE_GB", 10**9):
            code, _, err = self.cli("corpus")
        self.assertEqual(code, 1)
        self.assertIn("GB free", err)

    def test_a_missing_or_damaged_file_is_linked_from_study(self):
        self.corpus()
        name = "star-7-10-tcp-off-s1"
        calls = len(self.calls())
        for key in ("obs", "facts"):
            whole = self.at(key, name).read_bytes()
            self.at(key, name).unlink()
            code, out, err = self.cli("corpus")
            self.assertEqual((code, err), (0, ""))
            self.assertIn("1 runs linked from study/", out)
            self.assertEqual(self.at(key, name).read_bytes(), whole)
            file = {"obs": "obs.jsonl", "facts": "facts.json"}[key]
            self.assertTrue((self.at("study", name) / file).samefile(self.at(key, name)))
        # The validation runs have no study copy.
        self.at("obs", "star-7-10-tcp-off-s5").unlink()
        code, _, err = self.cli("corpus")
        self.assertEqual(code, 1)
        self.assertIn("1 of the 8 runs are missing", err)
        self.assertEqual(len(self.calls()), calls)
        self.corpus()

    def test_a_damaged_study_is_linked_or_dumped_again(self):
        self.corpus()
        name = "star-7-10-tcp-off-s1"
        d, obs = self.at("study", name), self.at("obs", name)
        # A copy of the lines is a link again.
        copy = (d / "obs.jsonl").read_bytes()
        (d / "obs.jsonl").unlink()
        (d / "obs.jsonl").write_bytes(copy)
        (d / "facts.json").unlink()
        n = len(self.calls())
        self.corpus()
        self.assertTrue((d / "obs.jsonl").samefile(obs))
        self.assertTrue((d / "facts.json").samefile(self.at("facts", name)))
        self.assertEqual(len(self.calls()), n)
        # Changed, missing or unrecorded tokens are dumped again, and no other's.
        for damage in (lambda: (d / "tokens.bin").write_bytes(b"other"), lambda: (d / "schema.json").unlink(),
                       lambda: (d / "tokens.jsonl").write_text(""), lambda: (d / "sums.json").unlink()):
            n = len(self.calls())
            damage()
            self.corpus()
            self.assertEqual(len(self.calls()), n + 1)
            self.assertTrue(rd.tokens_whole(d))
            self.assertTrue((d / "obs.jsonl").samefile(obs))
        # The lines changed in place are the study's too: they are made again, and both follow.
        obs.chmod(0o644)
        whole = obs.read_bytes()
        obs.write_bytes(whole + b"\n")
        code, _, err = self.cli("corpus")
        self.assertEqual(code, 1)
        self.assertIn("--db names the lake", err)
        self.corpus()
        self.assertEqual(obs.read_bytes(), whole)
        self.assertTrue((d / "obs.jsonl").samefile(obs))
        self.assertEqual(obs.stat().st_mtime, 0)

    def test_what_a_killed_call_left_is_removed(self):
        self.corpus()
        left = [self.work / "obs/dev/.r0.jsonl.12", self.work / "obs/validation/.r1.json.12", self.work / "study/.no-truth",
                self.at("study", "star-7-10-tcp-off-s1") / ".obs.jsonl.9", self.state / "replay-truth/.meta.json.7",
                self.state / "replay-truth/dev/.x.json.7"]
        for f in left:
            f.write_text("x")
        for d in (self.work / "study/.tmp-r9", self.work / "check-ab"):
            d.mkdir()
            (d / "f").write_text("x")
        before = {p for p in [*self.work.rglob("*"), *(self.state / "replay-truth").rglob("*")]} - set(left)
        self.corpus()
        for f in left:
            self.assertFalse(f.exists(), f)
        self.assertEqual({p for p in [*self.work.rglob("*"), *(self.state / "replay-truth").rglob("*")]},
                         {p for p in before if not str(p).startswith((str(self.work / "study/.tmp-r9"), str(self.work / "check-ab")))})

    def test_the_truths_directory_is_its_owners(self):
        self.corpus()
        self.assertEqual((self.state / "replay-truth").stat().st_mode & 0o777, 0o700)

    def test_answers_and_unwritten_sends_are_no_units_links(self):
        # A push to viewer 1, another to viewer 2, then an answer to 3 and an unwritten push to 4.
        sends = [fx.send(0, 8, 1000, peer=1), fx.send(1, 9, 1500, peer=2), fx.send(2, 10, 2000, how=1, peer=3),
                 fx.send(3, 11, 2500, written=0, peer=4)]
        self.assertEqual(rd.unit_links({"sends": sends}), [(1_500_000, 2)])
        self.assertEqual(rd.unit_links({"sends": sends[2:]}), [])

    def test_a_stopped_call_goes_on_and_a_run_without_a_lake_is_refused(self):
        with mock.patch.object(rd, "CORPUS_LIMIT", -1), mock.patch.object(rd, "BATCH", 3):
            code, out, _ = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 3)
        self.assertIn("call again", out)
        self.assertFalse((self.state / "replay-truth/manifest.json").exists())
        code, _, err = self.cli("run", "--weights", str(self.weights), "--note", "x")
        self.assertEqual(code, 1)
        self.assertIn("no corpus", err)
        code, _, err = self.cli("corpus")
        self.assertEqual(code, 1)
        self.assertIn("--db names the lake", err)
        self.corpus()
        self.assertTrue((self.state / "replay-truth/manifest.json").exists())

    def test_a_lake_whose_hand_net_is_off_fails(self):
        with mock.patch.object(rd, "KNOWN", {"pooled": 2.0}):
            code, _, err = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 1)
        self.assertIn("aren't the corpus's", err)

    def test_the_truth_waits_for_the_bench_and_hand_that_began_it(self):
        with mock.patch.object(rd, "CORPUS_LIMIT", -1), mock.patch.object(rd, "BATCH", 3):
            self.assertEqual(self.cli("corpus", "--db", str(self.db))[0], 3)
        rd.HAND.write_text('{"cap": 1}\n')
        code, out, _ = self.cli("corpus", "--db", str(self.db))
        self.assertEqual(code, 0)
        self.assertIn("starting again", out)
        held = json.loads(self.at("truth", "star-7-10-tcp-off-s1").read_text())
        self.assertEqual({r[5] for r in held["rows"]}, {1})

    def test_the_workers_and_children_run_without_strims_variables(self):
        os.environ["STRIMS_SIM_TICK_US"] = "5"
        os.environ["STRIMS_X"] = "y"
        self.corpus()
        self.run_dev()
        self.assertTrue(self.calls())
        self.assertEqual({k for c in self.calls() for k in c["strims"]}, set())


class Workers(unittest.TestCase):
    def test_a_worker_has_its_lake_and_no_strims_variable(self):
        code = (f"import sys;sys.path.insert(0,{str(HERE.parent)!r});import replay_dev as r,os;r.worker_setup('/lake');"
                "print(os.environ['SIM_DB_ROOT'], [k for k in os.environ if k.startswith('STRIMS_')])")
        got = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True,
                             env={**os.environ, "STRIMS_SIM_TICK_US": "5", "SIM_DB_ROOT": "/elsewhere"})
        self.assertEqual(got.stdout.strip(), "/lake []")

    def test_a_callers_git_settings_dont_move_the_records(self):
        with tempfile.TemporaryDirectory() as d:
            got = subprocess.run([sys.executable, str(HERE.parent / "replay_dev.py"), "ledger"], capture_output=True, text=True,
                                 cwd=d, env={**os.environ, "GIT_DIR": d, "GIT_COMMON_DIR": d})
        self.assertEqual(got.returncode, 0, got.stderr)
        self.assertIn("budget:", got.stdout)


class Charge(Case):
    def test_the_twentieth_dev_run_is_the_last_and_validation_has_its_own(self):
        self.corpus()
        self.fill(19)
        code, out, _ = self.run_dev()
        self.assertEqual(code, 0)
        self.assertIn("dev-20 charged (0 dev uses left after it)", out)
        self.assertEqual(len(self.ledger()), 20)
        n = len(self.calls())
        code, _, err = self.run_dev()
        self.assertEqual((code, len(self.calls())), (1, n))
        self.assertIn("that budget is spent", err)
        self.assertEqual(len(self.ledger()), 20)
        # validation's own two, refused at the third
        for k in (1, 2):
            code, out, _ = self.cli("validate", "--weights", str(self.weights))
            self.assertEqual(code, 0)
            self.assertIn(f"validate-0{k} charged", out)
        n = len(self.calls())
        code, _, err = self.cli("validate", "--weights", str(self.weights))
        self.assertEqual((code, len(self.calls())), (1, n))
        self.assertIn("that budget is spent", err)
        self.assertEqual([e["kind"] for e in self.ledger()].count("validate"), 2)

    def test_a_run_is_charged_before_its_replays(self):
        self.corpus()
        seen = []
        real = rd.run_all

        def peek(tasks, limit, cwd, done=None):
            seen.append([(e["id"], e["status"]) for e in self.ledger()])
            return real(tasks, limit, cwd, done)

        with mock.patch.object(rd, "run_all", peek):
            code, _, _ = self.run_dev()
        self.assertEqual(code, 0)
        self.assertEqual(seen, [[("dev-01", "started")]])
        (entry,) = self.ledger()
        self.assertEqual((entry["status"], entry["note"]), ("done", "a change"))
        self.assertIn("candidate", entry["headline"])

    def test_the_truth_is_read_after_the_charge(self):
        self.corpus()
        seen = []
        real = rd.Truth.read

        def read(this, name):
            seen.append([e["status"] for e in self.ledger()])
            return real(this, name)

        with mock.patch.object(rd.Truth, "read", read):
            self.run_dev()
        self.assertEqual(len(seen), 4)
        self.assertEqual({tuple(s) for s in seen}, {("started",)})

    def test_refused_weights_charge_nothing(self):
        self.corpus()
        n = len(self.calls())
        self.weights.write_text('{"bad": "the net costs 9 FLOPs, past the cap of 8"}')
        code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("\n  the net costs 9 FLOPs, past the cap of 8", err)
        self.assertEqual(self.ledger(), [])
        self.assertEqual(len(self.calls()), n + 1)
        self.assertEqual(list(self.work.glob("check-*")), [])
        self.weights.write_text("not json")
        self.assertEqual(self.run_dev()[0], 1)
        self.weights.unlink()
        self.assertEqual(self.run_dev()[0], 1)
        self.assertEqual(self.cli("validate", "--weights", str(self.weights))[0], 1)
        self.assertEqual(self.ledger(), [])
        self.assertFalse((self.state / "replay").exists())

    def test_a_changed_corpus_charges_nothing(self):
        self.corpus()
        p = self.at("obs", "star-7-10-tcp-off-s1")
        p.chmod(0o644)
        p.write_text(p.read_text() + "\n")
        code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("missing or changed here", err)
        self.assertEqual(self.ledger(), [])
        # A validation file changed is validation's alone.
        q = self.at("obs", "star-7-10-tcp-off-s5")
        q.chmod(0o644)
        q.unlink()
        code, _, err = self.cli("validate", "--weights", str(self.weights))
        self.assertEqual(code, 1)
        self.assertEqual(self.ledger(), [])

    def test_a_changed_truth_charges_nothing(self):
        self.corpus()
        p = self.at("truth", "star-7-10-tcp-off-s1")
        p.chmod(0o644)
        p.write_text(p.read_text().replace(str(TRUTH), str(TRUTH + 1), 1))
        code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("isn't the manifest's", err)
        self.assertEqual(self.ledger(), [])

    def test_a_failure_past_the_charge_is_spent(self):
        self.corpus()
        self.weights.write_text('{"crash": 1}')
        code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("it crashed; dev-01 is spent, marked failed in the ledger", err)
        (entry,) = self.ledger()
        self.assertEqual((entry["status"], entry["id"]), ("failed", "dev-01"))
        self.assertIn("it crashed", entry["reason"])
        self.assertIn("wall", entry)
        self.assertIn("budget: 19 of 20 dev uses left", self.cli("ledger")[1])
        code, out, _ = self.cli("ledger")
        self.assertIn("dev-01", out)
        self.assertIn("failed", out)

    def test_a_signal_kills_the_children_and_is_spent(self):
        self.corpus()

        def stopper(tasks, limit, cwd, done=None):
            raise rd.Stopped("stopped by SIGTERM")

        with mock.patch.object(rd, "run_all", stopper):
            code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("stopped by SIGTERM; dev-01 is spent", err)
        with mock.patch.object(rd, "run_all", side_effect=KeyboardInterrupt):
            code, _, err = self.run_dev()
        self.assertEqual(code, 130)
        self.assertEqual([e["reason"] for e in self.ledger()], ["stopped by SIGTERM", "interrupted"])

    def test_a_bench_rebuilt_under_the_run_is_spent(self):
        self.corpus()
        whole = self.frozen.read_text()
        real, append = rd.run_all, rd.Ledger.append

        def after_the_charge(this, entry):
            append(this, entry)
            self.change(self.frozen, whole + "# another\n")

        def under_the_replays(tasks, *a):
            real(tasks, *a)
            self.change(self.frozen, whole + "# another\n")

        for where in (mock.patch.object(rd.Ledger, "append", after_the_charge), mock.patch.object(rd, "run_all", under_the_replays)):
            with where, self.assertRaisesRegex(Failed, "rebuilt during the run; dev-0[12] is spent"):
                self.harness().use("dev", rd.Weights(self.weights), "x")
            self.change(self.frozen, whole)
        self.assertEqual([e["status"] for e in self.ledger()], ["failed", "failed"])
        # One rebuilt by then replays nothing.
        self.assertEqual([len(list((self.work / f"runs/{u}/readings").iterdir())) for u in ("dev-01", "dev-02")], [0, 4])

    def test_a_started_entry_is_spent(self):
        self.corpus()
        self.fill(1)
        code, out, _ = self.run_dev()
        self.assertEqual(code, 0)
        self.assertIn("dev-02 charged (18 dev uses left after it)", out)

    def path(self):
        return self.state / "replay-ledger.jsonl"

    def test_a_torn_ledger_line_is_spent_and_eats_no_line(self):
        self.corpus()
        whole = json.dumps({"n": 1, "id": "dev-01", "kind": "dev", "status": "done", "time": "t", "note": ""})
        for torn in ('{"n": 2, "id": "dev-02", "ki', '{"n": 2, "kind": "test", "id": "x"}', "[]", '{"kind": "dev"}',
                     '{"n": true, "id": "a", "kind": "dev"}', '{"n": 2, "kind": "dev"}', "\xff\xfe", '{"n": 1}{"n": 2}'):
            self.path().write_bytes((whole + "\n" + torn).encode("latin-1"))
            h = self.harness()
            self.assertEqual((h.ledger.left("dev"), h.ledger.left("validate")), (18, 1), torn)
            code, out, _ = self.run_dev()
            self.assertEqual(code, 0, torn)
            # The torn line stays as it was, the run's is a line of its own.
            raw = self.path().read_bytes().splitlines()
            self.assertEqual(raw[1], torn.encode("latin-1"))
            self.assertEqual((len(raw), [e["id"] for e in self.ledger()]), (3, ["dev-01", "dev-03"]), torn)
            self.assertEqual(json.loads(raw[2])["status"], "done")
            self.assertIn("budget: 17 of 20 dev uses left, 1 of 2 validate uses left", out)
            self.assertIn("1 lines that aren't a use", self.cli("ledger")[1])
        # What the review found: a whole line without its newline, then a run.
        shutil.rmtree(self.state / "replay")
        self.path().write_text(whole)
        self.assertEqual(self.run_dev()[0], 0)
        self.assertEqual([e["id"] for e in self.ledger()], ["dev-01", "dev-02"])
        self.assertEqual(self.harness().ledger.unreadable(), 0)

    def test_torn_lines_spend_each_budget_to_the_last(self):
        self.corpus()
        self.fill(18)
        with open(self.path(), "a") as f:
            f.write("torn\nalso torn\n")
        n = len(self.calls())
        code, _, err = self.run_dev()
        self.assertEqual((code, len(self.calls())), (1, n))
        self.assertIn("that budget is spent", err)
        code, _, err = self.cli("validate", "--weights", str(self.weights))
        self.assertEqual((code, len(self.calls())), (1, n))
        self.assertIn("that budget is spent", err)

    def test_a_use_never_takes_an_id_the_ledger_holds(self):
        self.corpus()
        self.path().write_text("".join(json.dumps({"n": n, "id": f"dev-{n:02d}", "kind": "dev"}) + "\n" for n in (1, 3)))
        self.assertEqual(self.run_dev()[0], 0)
        self.assertEqual([e["id"] for e in self.ledger()], ["dev-01", "dev-03", "dev-04"])
        self.assertEqual(self.ledger()[-1]["n"], 4)

    def test_an_update_keeps_the_other_lines(self):
        self.state.mkdir()
        raw = b'{"n": 1,   "id": "dev-01", "kind": "dev"}\ntorn \xff\n{"n": 2, "id": "dev-02", "kind": "dev"}\n'
        self.path().write_bytes(raw)
        rd.Ledger(self.path()).update(2, {"status": "done"})
        lines = self.path().read_bytes().splitlines()
        self.assertEqual(lines[:2], raw.splitlines()[:2])
        self.assertEqual(json.loads(lines[2]), {"n": 2, "id": "dev-02", "kind": "dev", "status": "done"})

    def test_a_reader_that_goes_away_leaves_the_use_done(self):
        self.corpus()

        class Gone(io.StringIO):
            def __init__(this, at):
                super().__init__()
                this.at = at

            def write(this, text):
                if this.at in this.getvalue() + text:
                    raise BrokenPipeError
                return super().write(text)

        for i, at in enumerate(("charged (", "bucket=off", "headline"), 1):
            h = self.harness(Gone(at))
            entry = h.use("dev", rd.Weights(self.weights), "x")
            self.assertEqual(entry["status"], "done", at)
            self.assertIsNone(h.out)
            self.assertEqual(self.ledger()[-1]["status"], "done", at)
            self.assertNotIn("reason", self.ledger()[-1])
        # Before a charge it stops the call and spends nothing.
        n = len(self.ledger())
        with mock.patch.object(rd.os, "dup2"), mock.patch.object(rd.sys, "stdout", mock.Mock(fileno=lambda: 1)):
            code = rd.main(["run", "--weights", str(self.weights), "--note", "x"], harness=self.harness(Gone("budget")))
        self.assertEqual((code, len(self.ledger())), (1, n))

    def test_a_use_done_is_not_marked_failed_by_what_follows(self):
        self.corpus()
        with mock.patch.object(rd, "hand_check", side_effect=KeyboardInterrupt):
            code, _, _ = self.run_dev()
        self.assertEqual(code, 130)
        self.assertEqual([e["status"] for e in self.ledger()], ["done"])
        real = rd.Harness.scored

        def interrupted(*a):
            real(*a)
            raise KeyboardInterrupt

        with mock.patch.object(rd.Harness, "scored", interrupted):
            code, _, _ = self.run_dev()
        self.assertEqual(code, 130)
        self.assertEqual([e["status"] for e in self.ledger()], ["done", "done"])

    def test_files_of_a_use_the_ledger_doesnt_hold_are_kept(self):
        self.corpus()
        self.run_dev()
        expected = ["dev-01"]
        for k in (1, 2):
            (self.state / "replay-ledger.jsonl").unlink()
            (self.work / "runs/dev-01/kept").write_text("x")
            self.assertEqual(self.run_dev()[0], 0)
            expected.append(f"dev-01.aside-{k}")
            self.assertEqual(sorted(p.name for p in (self.state / "replay").iterdir()), expected)
            self.assertEqual(sorted(p.name for p in (self.work / "runs").iterdir()), expected)
            self.assertTrue((self.work / f"runs/{expected[-1]}/kept").exists())
            self.assertIn("summary.json", {p.name for p in (self.state / f"replay/{expected[-1]}").iterdir()})

    def test_weights_are_the_frozen_benchs(self):
        self.corpus()
        self.assertEqual((self.frozen.read_bytes(), self.frozen.stat().st_mode & 0o777), (self.fake.read_bytes(), 0o555))
        # This checkout's bench is the corpus's alone.
        self.fake.write_text(FAKE.replace('net.get("ramp", 0)', "1"))
        self.assertIn("isn't the frozen one", self.cli("corpus")[1])
        n = len(Path(f"{self.fake}.log").read_text().splitlines())
        self.assertEqual(self.run_dev()[0], 0)
        self.assertEqual(len(Path(f"{self.fake}.log").read_text().splitlines()), n)
        self.assertEqual({c for _, c in self.readings("dev-01")}, {900000})
        self.assertEqual(self.ledger()[0]["bench_sha256"], rd.sha256(FAKE.encode()))

    def test_weights_are_replayed_by_the_frozen_bench_and_nothing_more(self):
        self.corpus()
        real, seen = rd.run_all, []

        def run_all(tasks, *a):
            seen.extend(tasks)
            return real(tasks, *a)

        with mock.patch.object(rd, "run_all", run_all), mock.patch.object(rd.Harness, "check_sandbox", side_effect=AssertionError), \
                mock.patch.object(rd.Harness, "canary", side_effect=AssertionError), mock.patch.object(rd, "sandbox", side_effect=AssertionError):
            self.assertEqual(self.run_dev()[0], 0)
        work, net = self.work / "runs/dev-01/readings", self.state / "replay/dev-01/weights.json"
        self.assertEqual([tuple(t) for t in seen], [
            (n, [str(self.frozen), "replay", "--obs", str(self.work / f"obs/dev/{n}.jsonl"), "--meters", f"looped:{net}"], work / f"{n}.jsonl")
            for n in self.infos("dev")
        ])

    def readings(self, use):
        return [r for p in sorted((self.work / f"runs/{use}/readings").iterdir()) for r in rd.read_readings(p.read_text(), p.stem)]

    def test_a_frozen_bench_that_isnt_the_manifests_is_refused(self):
        self.corpus()
        n = len(self.calls())
        argvs = [("run", "--weights", str(self.weights), "--note", "x"), ("validate", "--weights", str(self.weights))]
        argvs += [("run", "uplink", "--commit", COMMIT, "--note", "x"), ("validate", "uplink", "--commit", COMMIT)]
        for change in (lambda: self.change(self.frozen, FAKE + "# another\n"), self.frozen.unlink):
            change()
            for argv in argvs:
                code, _, err = self.cli(*argv)
                self.assertEqual(code, 1)
                self.assertIn("the frozen bench the manifest names is", err)
        self.assertEqual((self.ledger(), len(self.calls())), ([], n))
        self.assertFalse((self.state / "replay").exists())
        # `corpus` puts it back where this checkout's is it.
        self.corpus()
        self.assertEqual(self.frozen.read_text(), FAKE)

    def test_the_tools_changes_are_dirty_too(self):
        repo = self.tmp / "repo"
        repo.mkdir()
        run = lambda *a: subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *a],
                                        cwd=repo, check=True, capture_output=True)
        run("init", "-q")
        for d in ("crates", "hack/meterbench", "hack/looped-meter", "hack/other"):
            (repo / d).mkdir(parents=True)
            (repo / d / "x").write_text("1")
        run("add", "-A")
        run("commit", "-q", "-m", "x")
        self.assertIs(rd.provenance(repo)["dirty"], False)
        for d, dirty in (("hack/other", False), ("crates", True), ("hack/meterbench", True), ("hack/looped-meter", True)):
            (repo / d / "x").write_text("2")
            self.assertIs(rd.provenance(repo)["dirty"], dirty, d)
            (repo / d / "x").write_text("1")

    def test_one_call_at_a_time(self):
        self.corpus()
        with self.harness().lock():
            code, _, err = self.run_dev()
        self.assertEqual(code, 1)
        self.assertIn("another replay_dev.py call holds", err)

    def test_a_dev_run_needs_a_note(self):
        self.corpus()
        code, _, err = self.cli("run", "--weights", str(self.weights), "--note", " ")
        self.assertEqual(code, 1)
        self.assertEqual(self.ledger(), [])

    def test_the_snapshot_and_the_writer_are_kept(self):
        self.corpus()
        (self.weights.parent / "write_weights.py").write_text("x = 1\n")
        self.run_dev()
        d = self.state / "replay" / "dev-01"
        self.assertEqual((d / "weights.json").read_text(), self.weights.read_text())
        self.assertEqual((d / "write_weights.py").read_text(), "x = 1\n")
        snap = json.loads((d / "snapshot.json").read_text())
        self.assertEqual((snap["note"], snap["id"]), ("a change", "dev-01"))
        self.assertTrue((self.at("readings", "star-7-10-tcp-off-s1")).exists())
        self.assertEqual(json.loads((d / "summary.json").read_text())["id"], "dev-01")


@needs_sandbox
class Programs(Case):
    """A meter of a commit's bench: its record, what refuses it before a
    charge, its sandbox, the canary and the dry run."""

    def setUp(self):
        super().setUp()
        self.corpus()

    def candidate(self, *changes):
        text = FAKE
        for a, b in changes:
            self.assertIn(a, text)
            text = text.replace(a, b)
        self.change(self.program, text)

    def refused(self, code, err, why):
        self.assertEqual(code, 1)
        self.assertIn(why, err)
        self.assertEqual(self.ledger(), [])
        self.assertFalse((self.state / "replay").exists())
        self.assertEqual(list(self.work.glob("check-*")), [])

    def test_a_programs_record_is_its_meter_commit_and_benches(self):
        code, out, err = self.run_program()
        self.assertEqual((code, err), (0, ""))
        (entry,) = self.ledger()
        mine, frozen = rd.sha256(self.program.read_bytes()), rd.sha256(FAKE.encode())
        self.assertNotEqual(mine, frozen)
        want = {"meter": "uplink", "commit": COMMIT, "dirty": False, "bench_sha256": mine, "reference_bench_sha256": frozen, "note": "a change"}
        self.assertEqual({k: entry[k] for k in want}, want)
        self.assertEqual((entry["id"], entry["status"], entry["sha256"], entry["write_weights_sha256"]), ("dev-01", "done", None, None))
        self.assertEqual(set(entry["harness"]), {"commit", "dirty"})
        d = self.state / "replay/dev-01"
        self.assertEqual(sorted(p.name for p in d.iterdir()), ["snapshot.json", "summary.json", "tables.txt"])
        snap = json.loads((d / "snapshot.json").read_text())
        self.assertEqual({k: snap[k] for k in want}, want)
        self.assertEqual((snap["id"], snap["kind"], snap["harness"]), ("dev-01", "dev", entry["harness"]))
        summary = json.loads((d / "summary.json").read_text())
        self.assertEqual({k: summary[k] for k in ("meter", "commit", "bench_sha256", "reference_bench_sha256")},
                         {k: want[k] for k in ("meter", "commit", "bench_sha256", "reference_bench_sha256")})
        self.assertEqual(summary["reference"]["bench_sha256"], frozen)
        # What it read, put beside the hand net's readings, which are the frozen bench's.
        got = summary["groups"]["family"]["star"]
        self.assertEqual((got["candidate"]["e50"], got["hand"]["e50"]), (rd.rounded(math.log2(800_000 / TRUTH)), rd.rounded(math.log2(600_000 / TRUTH))))
        self.assertIn(f"uplink@{COMMIT[:9]}: a change", self.cli("ledger")[1])
        self.assertEqual(self.candidates.asked, [(COMMIT[:9], rd.FRESH_LIMIT)])

    def test_the_rows_are_the_weights(self):
        self.assertEqual(self.run_dev()[0], 0)
        self.assertEqual(self.run_program()[0], 0)
        a, b = (json.loads((self.state / f"replay/{u}/summary.json").read_text()) for u in ("dev-01", "dev-02"))
        self.assertEqual((a["rows"], a["runs"]), (b["rows"], b["runs"]))
        for meter in ("hand", "main_capacity", "main_budget"):
            self.assertEqual(a["headline"][meter], b["headline"][meter])

    def test_validate_takes_a_program(self):
        code, out, err = self.cli("validate", "uplink", "--commit", COMMIT)
        self.assertEqual((code, err), (0, ""))
        (entry,) = self.ledger()
        self.assertEqual((entry["id"], entry["meter"], entry["status"]), ("validate-01", "uplink", "done"))
        self.assertFalse((self.work / "runs/validate-01").exists())

    def test_a_name_the_bench_hasnt_charges_nothing(self):
        code, _, err = self.run_program(meter="gcc")
        self.refused(code, err, "\n  no meter gcc")
        for name in ("a,b", "../x", "a b", "-x", "a" * 33):
            with self.assertRaisesRegex(Failed, "named by one of the bench's meters"):
                rd.Program(name, COMMIT).read()

    def test_a_commit_that_isnt_there_charges_nothing(self):
        code, _, err = self.cli("run", "uplink", "--commit", "beef", "--note", "x")
        self.refused(code, err, "beef names no commit here; nothing is spent (`replay_dev.py build --commit beef` builds it)")

    def test_a_command_line_is_a_program_or_weights(self):
        for argv in (["uplink"], [], ["--commit", COMMIT], ["uplink", "--commit", COMMIT, "--weights", "w"], ["looped:w", "--commit", COMMIT],
                     ["uplink", "--weights", "w"], ["--weights", "w", "--commit", COMMIT]):
            code, _, err = self.cli("run", *argv, "--note", "x")
            self.refused(code, err, "--commit")
        # A looped meter named is its weights, read by the frozen bench.
        code, _, err = self.cli("run", f"looped:{self.weights}", "--note", "x")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(self.ledger()[0]["sha256"], rd.sha256(self.weights.read_bytes()))
        self.assertNotIn("meter", self.ledger()[0])

    def test_the_help_says_how_weights_are_named(self):
        for argv in (["--help"], ["run", "--help"]):
            out = io.StringIO()
            with contextlib.redirect_stdout(out), self.assertRaises(SystemExit):
                rd.main(argv)
            self.assertIn("run --weights PATH", " ".join(out.getvalue().split()))
        code, _, err = self.cli("run", str(self.weights), "--note", "x")
        self.refused(code, err, "weights are `--weights PATH`")

    def test_a_dev_program_needs_a_note(self):
        self.refused(*self.run_program(note=" ")[::2], "--note")

    def test_a_program_that_crashes_past_the_charge_is_spent(self):
        self.candidate(("out = []", "out = []\nif meter == 'uplink' and sys.stdin.seek(0, 2) > 1000:\n    sys.exit('Error: it crashed')\nsys.stdin.seek(0)"))
        self.refused(*self.run_program()[::2], "the canary: uplink's")
        with mock.patch.object(rd.Harness, "canary"):
            code, _, err = self.run_program()
        self.assertEqual(code, 1)
        self.assertIn("it crashed; dev-01 is spent, marked failed in the ledger", err)
        self.assertEqual([e["status"] for e in self.ledger()], ["failed"])

    def test_readings_that_arent_numbers_are_spent(self):
        for change, why in (('"cap": "1" if meter == "uplink" else c}', "readings aren't numbers"), ('"gap" if meter == "uplink" else "cap": c}', "isn't readings")):
            self.candidate(('"cap": c}', change))
            before = len(self.ledger())
            code, _, err = self.run_program()
            self.assertEqual((code, len(self.ledger())), (1, before))
            self.assertRegex(err, f"the canary: uplink: .*{why}.*; nothing is spent")
            with mock.patch.object(rd.Harness, "canary"):
                code, _, err = self.run_program()
            self.assertEqual(code, 1)
            self.assertIn(f"{why}; dev-{before + 1:02d} is spent", err)

    def test_what_a_program_says_is_a_bounded_line_of_its_record(self):
        # A flood of it blocks nothing, and is nothing to a program that ends well.
        self.candidate(("out = []", "sys.stderr.write('flood ' * 300000)\nout = []"))
        self.assertEqual(self.run_program()[0], 0)
        self.candidate(("out = []", "sys.exit('x\\n' * 500000 + '\\x1b[2J\\u202e' + 'why' * 200 + '\\n') if meter == 'uplink' else None\nout = []"))
        with mock.patch.object(rd.Harness, "canary"), mock.patch.object(rd.Harness, "check_program"):
            code, _, err = self.run_program()
        self.assertEqual(code, 1)
        entry = self.ledger()[-1]
        self.assertEqual(entry["status"], "failed")
        self.assertTrue(entry["reason"].isprintable())
        self.assertRegex(entry["reason"], r"^r[0-9a-f]{16}: \?\[2J\?(why)+w?h?$")
        self.assertEqual(len(entry["reason"]), rd.REASON)
        self.assertLess(len(err), 3 * rd.REASON)
        self.assertTrue(err.replace("\n", "").isprintable())

    def test_only_the_last_of_what_a_program_says_is_read(self):
        with tempfile.TemporaryFile() as err:
            err.write(b"one\ntwo\n\n")
            self.assertEqual(rd.last_line(err, 1), "two")
            with mock.patch.object(rd, "ERR_KEPT", 4):
                self.assertEqual(rd.last_line(err, 1), "wo")
            self.assertEqual(rd.last_line(err, 153), "it wrote past 16 MiB")
            err.seek(0)
            err.truncate()
            self.assertEqual(rd.last_line(err, 7), "exit 7")
            err.write(b"\xff\x00" * rd.REASON)
            self.assertEqual(rd.last_line(err, 1), "\ufffd?" * (rd.REASON // 2))

    def test_what_a_program_writes_is_bounded(self):
        with mock.patch.object(rd, "OUT_LIMIT", 1 << 20):
            for script, why in (("exec yes", "it wrote past 1 MiB"), ("exec yes >&2", "it wrote past 1 MiB"), ("yes > /out/x; wc -c < /out/x >&2; exit 3", "1048576")):
                self.change(self.program, f"#!/bin/sh\n{script}\n")
                to = self.tmp / "said"
                with self.assertRaisesRegex(Failed, f"^a: {why}$"):
                    rd.run_all([("a", rd.sandbox(self.program), to, os.devnull)], 60, self.tmp)
                self.assertLessEqual(to.stat().st_size, 1 << 20)
            self.change(self.program, "#!/bin/sh\nyes\n")
            with mock.patch.object(rd, "CHECK_LIMIT", 5):
                code, _, err = self.run_program()
            self.refused(code, err, "the bench refused uplink (nothing spent, nothing logged):\n  it ran past 5 s")

    def test_a_candidates_bench_replaced_under_its_run_is_spent(self):
        append = rd.Ledger.append

        def replaced(this, entry):
            append(this, entry)
            self.change(self.program, FAKE + "# another\n")

        with mock.patch.object(rd.Ledger, "append", replaced):
            code, _, err = self.run_program()
        self.assertIn("rebuilt during the run; dev-01 is spent", err)

    # --- the sandbox ---

    def peek(self, code):
        """A candidate whose readings are 1 where `code` (which says `seen`)
        found anything."""
        self.candidate(("out = []", f"seen = []\n{code}\nif seen and meter == 'uplink':\n    cap = 1.0\nout = []"))

    def caps(self, use="dev-01"):
        return {c for p in (self.work / f"runs/{use}/readings").iterdir() for _, c in rd.read_readings(p.read_text(), p.stem)}

    def test_a_program_reads_no_truth_no_repository_and_no_home(self):
        (self.state / "lake").write_text("x")
        # The lake is in no .git directory, nor are cargo's settings.
        lake, config = self.tmp / "lake/jobs.parquet", self.tmp / ".cargo/config.toml"
        for p in (lake, config):
            p.parent.mkdir()
            p.write_text("x")
        common = rd.dev_run.state_root(rd.REPO).parent
        paths = [self.state, self.state / "replay-truth", self.at("truth", "star-7-10-tcp-off-s1"), self.state / "lake", self.work,
                 self.at("obs", "star-7-10-tcp-off-s1"), rd.REPO, rd.REPO / ".git", common, Path.home(), self.tmp, self.fake, self.frozen, lake, config,
                 rd.REPO / ".cargo/config.toml", common / "looped-meter", "/proc/self/fd/0", "/proc", "/etc/passwd", "/var", "/run", "/mnt"]
        for path in paths[:16]:
            self.assertTrue(os.path.exists(path), path)
        self.peek(f"seen = [p for p in {[str(x) for x in paths]!r} if os.path.exists(p)]\n"
                  f"for p in {[str(x) for x in paths]!r}:\n"
                  "    try:\n        open(p).close()\n        seen.append(p)\n    except IsADirectoryError:\n        seen.append(p)\n"
                  "    except OSError:\n        pass")
        code, _, err = self.run_program()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(self.caps(), {800000})
        # The same peek outside the sandbox sees them.
        with open(self.at("obs", "star-7-10-tcp-off-s1")) as lines:
            got = subprocess.run([self.program, "replay", "--meters", "uplink"], stdin=lines, capture_output=True, text=True, check=True)
        self.assertEqual({c for _, c in rd.read_readings(got.stdout, "x")}, {1})

    def test_a_program_writes_its_out_alone_and_reaches_no_network(self):
        self.peek(
            "import socket\n"
            "for p in ('/x', '/usr/x', '/meter', '/out/../y', '/tmp/x'):\n"
            "    try:\n        open(p, 'a').close()\n        seen.append(p)\n    except OSError:\n        pass\n"
            "try:\n    if os.listdir('/out'):\n        seen.append('kept')\n    open('/out/z', 'w').write('x')\nexcept OSError as e:\n    seen.append('/out')\n"
            "try:\n    socket.create_connection(('127.0.0.1', PORT), 1)\n    seen.append('net')\nexcept OSError:\n    pass\n"
            "seen += [k for k in os.environ if k not in ('PATH', 'PWD', 'LC_CTYPE')]"
        )
        with socket.create_server(("127.0.0.1", 0)) as server:
            self.change(self.program, self.program.read_text().replace("PORT", str(server.getsockname()[1])))
            os.environ["SECRET"] = "x"
            code, _, err = self.run_program()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(self.caps(), {800000})

    def test_a_sandbox_that_isnt_one_charges_nothing(self):
        real = rd.sandbox

        def without(*gone):
            return lambda p, files=(): [w for w in real(p, files) if w not in gone]

        def instead(a, *b):
            return lambda p, files=(): [x for w in real(p, files) for x in (b if w == a else (w,))]

        shared = ("--unshare-user", "--unshare-ipc", "--unshare-pid", "--unshare-uts")
        env = {"PATH": os.environ["PATH"], "LEAKED": "x"}
        for words, why in (
            (lambda p, files=(): [str(p)], "LEAKED is set"),
            (without("--clearenv"), "LEAKED is set"),
            (instead("--clearenv", "--clearenv", "--setenv", "LATER", "a\nPATH=b"), "LATER is set"),
            (instead("--unshare-all", *shared), "the network is there"),
            (lambda p, files=(): real(p, [*files, (str(self.state), self.state)]), f"{self.state} is there"),
            (lambda p, files=(): real(p, [*files, (str(self.work / "x"), self.state)]), f"{self.work} is there"),
            (lambda p, files=(): real(p, [*files, (str(Path.home()), self.state)]), f"{Path.home()} is there"),
            (without("--remount-ro", "/"), "/ is writable"),
        ):
            with self.subTest(why):
                with mock.patch.object(rd, "sandbox", words), mock.patch.dict(os.environ, env, clear=True):
                    code, _, err = self.run_program()
                self.refused(code, err, "the sandbox of a candidate's replays isn't one: ")
                self.assertIn(f"{why}; nothing is spent", err)
        for tool in ("BWRAP", "PRLIMIT", "BASH"):
            with mock.patch.object(rd, tool, "/no/tool"):
                code, _, err = self.run_program()
            self.refused(code, err, "isn't one: no /no/tool; nothing is spent")

    def test_a_network_that_isnt_seen_is_no_proof_there_is_none(self):
        with mock.patch.object(rd, "KNOCK", "exit 1"):
            self.refused(*self.run_program()[::2], "nothing here tells whether it has a network")

    def test_a_programs_replays_are_killed_with_the_harness(self):
        self.change(self.program, "#!/bin/sh\nexec sleep 61.5\n")
        with self.assertRaises(rd.Overran):
            rd.run_all([("a", [*rd.sandbox(self.program)], os.devnull, os.devnull)], 0.5, self.tmp)
        for _ in range(100):
            if "sleep 61.5" not in (left := subprocess.run(["ps", "-eo", "args"], capture_output=True, text=True).stdout):
                break
            time.sleep(0.05)
        self.assertNotIn("sleep 61.5", left)

    # --- the canary ---

    def test_a_bench_that_reads_the_canary_otherwise_charges_nothing(self):
        for change in (('o["t"]', 'o["t"] + 0', 'cap + net', 'cap * (1 + (weights != meter)) + net'),
                       ('"meter": "looped:w"', '"meter": "looped:w" + "x" * (weights != meter)')):
            self.candidate(*zip(change[::2], change[1::2]))
            for argv in (("run", "uplink", "--commit", COMMIT, "--note", "x"), ("validate", "uplink", "--commit", COMMIT),
                         ("run", "uplink", "--commit", COMMIT, "--dry")):
                code, out, err = self.cli(*argv)
                self.refused(code, err, "the canary: the candidate's bench doesn't read looped2.json as the frozen one")
                self.assertIn("20 of 20 dev uses left, 2 of 2 validate uses left", out)
                self.assertFalse((self.work / "runs").exists())

    def test_the_canary_reads_a_run_of_each_stack_and_bucket(self):
        n = len(self.calls())
        code, out, _ = self.run_program()
        self.assertIn("canary: looped2.json reads as by the frozen bench on 2 runs, 0 of them as a DEV use left it", out)
        # The frozen bench's calls; the candidate's leave no log.
        self.assertEqual(len(self.calls()) - n, 2)
        infos = {n: i for n, i in self.infos("dev").items()}
        self.assertEqual({(i.stack, i.bucket) for i in rd.one_each(infos).values()}, {("tcp", "off"), ("tcp", "profiles")})

    def test_the_canary_is_also_what_a_dev_use_of_it_left(self):
        self.weights.write_text(CANARY)
        self.assertEqual(self.run_dev()[0], 0)
        code, out, _ = self.run_program()
        self.assertEqual(code, 0)
        self.assertIn("on 2 runs, 2 of them as a DEV use left it", out)
        for p in (self.work / "runs/dev-01/readings").iterdir():
            p.write_text(p.read_text().replace("700000", "700001"))
        code, _, err = self.run_program()
        self.assertEqual(code, 1)
        self.assertIn("the DEV uses of it did", err)
        self.assertEqual(len(self.ledger()), 2)
        # A use of other weights, or one that failed, isn't one.
        path = self.state / "replay-ledger.jsonl"
        raw = path.read_text()
        for a, b in ((rd.CANARY_SHA, "0" * 64), ('"status": "done"', '"status": "failed"')):
            path.write_text(raw.replace(a, b))
            self.assertEqual(self.run_program("--dry")[0], 0)

    def test_the_readings_a_use_left_are_found_in_another_checkout(self):
        self.weights.write_text(CANARY)
        self.assertEqual(self.run_dev()[0], 0)
        other = self.tmp / "other" / "target" / "looped-meter" / "replay-dev" / "runs"
        other.parent.mkdir(parents=True)
        (self.work / "runs").rename(other)
        listed = f"worktree {self.tmp / 'other'}\n"
        with mock.patch.object(rd.dev_run, "git", lambda repo, *a: listed if a[0] == "worktree" else "x"):
            self.assertIn("2 of them as a DEV use left it", self.run_program("--dry")[1])

    def test_other_canary_weights_or_lines_charge_nothing(self):
        rd.CANARY.write_text('{"cap": 1}\n')
        self.refused(*self.run_program()[::2], "isn't the canary's weights")
        rd.CANARY.write_text(CANARY)
        for n in rd.one_each(self.infos("dev")):
            p = self.work / f"obs/dev/{n}.jsonl"
            p.chmod(0o644)
            p.write_text(p.read_text() + "\n")
        code, _, err = self.cli("validate", "uplink", "--commit", COMMIT)
        self.refused(code, err, "which the canary is read on, is missing or changed here")

    def test_a_canary_that_crashes_charges_nothing(self):
        self.candidate(("cap = net", "sys.exit('Error: no weights here')\n    cap = net"))
        self.refused(*self.run_program()[::2], "no weights here; nothing is spent")

    # --- the meter's own lines ---

    def test_a_meter_that_doesnt_read_the_lines_as_they_come_charges_nothing(self):
        start = "for line in open(obs) if obs else sys.stdin:"
        for changes, why in (
            # Its readings are at other times.
            ((('o["t"] % 200000 == 0', 'o["t"] % (200000 if meter != "uplink" else 400000) == 0'),), "its readings aren't at the frozen bench's times"),
            ((('"t": o["t"], "meter"', '"t": o["t"] + (meter == "uplink"), "meter"'),), "its readings aren't at the frozen bench's times"),
            # Two replays of the same lines are two.
            ((("out = []", "cap += (int.from_bytes(os.urandom(6), 'big') + 1) * (meter == 'uplink')\nout = []"),), "a second replay isn't the first"),
            # It reads what comes later: the last line, or how many there are.
            (((start, f"given = list(open(obs) if obs else sys.stdin)\nlast = json.loads(given[-1])\ncap += last['t'] * (meter == 'uplink')\nfor line in given:"),),
             "its readings to 26 s aren't those of the lines to 26 s alone"),
            (((start, "given = list(open(obs) if obs else sys.stdin)\ncap += len(given) * (meter == 'uplink')\nfor line in given:"),),
             "its readings to 26 s aren't those of the lines to 26 s alone"),
            # Or says nothing of the lines without their end.
            (((start, "given = list(open(obs) if obs else sys.stdin)\nfor line in given if meter != 'uplink' or '60000000' in given[-1] else []:"),),
             "its readings to 26 s aren't those of the lines to 26 s alone"),
        ):
            self.candidate(*changes)
            for argv in (("run", "uplink", "--commit", COMMIT, "--note", "x"), ("run", "uplink", "--commit", COMMIT, "--dry")):
                code, _, err = self.cli(*argv)
                self.refused(code, err, "the canary: uplink: ")
                self.assertIn(why, err)
        # One that reads all of them first, and says the same, does read them as they come.
        self.candidate((start, "for line in list(open(obs) if obs else sys.stdin):"))
        code, out, err = self.run_program()
        self.assertEqual((code, err), (0, ""))
        self.assertIn("uplink reads at its times, the same twice, and the first 26, 43 s the same alone", out)

    def test_each_runs_lines_are_cut_at_another_second(self):
        """One that reads ahead past any one second is found out by another."""
        start, real, cuts = "for line in open(obs) if obs else sys.stdin:", rd.until, []
        with mock.patch.object(rd, "until", lambda obs, secs: (cuts.append(secs), real(obs, secs))[1]):
            self.assertEqual(self.run_program("--dry")[0], 0)
        self.assertEqual(cuts, [26, 43])
        for at, why in ((26_200_000, "its readings to 43 s aren't those of the lines to 43 s alone"), (25_800_000, "its readings to 26 s aren't")):
            ahead = f"given = list(open(obs) if obs else sys.stdin)\nfor line in given:\n    cap += len(given) * (meter == 'uplink' and json.loads(line)['t'] == {at})"
            self.candidate((start, ahead))
            code, _, err = self.run_program()
            self.refused(code, err, why)

    def test_the_lines_to_a_reading(self):
        p = self.tmp / "lines"
        lines = ['{"o":"links","t":0}', '{"o":"ctx","t":0}', '{"o":"sent","t":30000000,"x":"ctx"}', '{"o":"ctx","t":30000000}', '{"o":"sent","t":29000000}',
                 '{"o":"ctx","t":60000000}']
        p.write_text("\n".join(lines) + "\n")
        self.assertEqual(rd.until(p, 30).decode().splitlines(), lines[:4])
        self.assertTrue(rd.until(p, 60).decode().endswith('60000000}\n'))
        with self.assertRaisesRegex(Failed, "no reading at 31 s"):
            rd.until(p, 31)

    # --- the dry run ---

    def test_a_dry_run_spends_and_logs_nothing(self):
        before = {p: p.read_bytes() for p in self.state.rglob("*") if p.is_file() and not p.name.endswith(".log")}
        with mock.patch.object(rd, "score", side_effect=AssertionError), mock.patch.object(rd.Truth, "read", side_effect=AssertionError):
            for argv in (("uplink", "--commit", COMMIT), ("--weights", str(self.weights))):
                code, out, err = self.cli("run", *argv, "--dry")
                self.assertEqual((code, err), (0, ""))
                self.assertIn("dry: 4 runs replayed", out)
                self.assertIn("1204 readings, 0 of them null; nothing is scored, spent or logged", out)
                self.assertNotIn("group", out)
        self.assertEqual({p: p.read_bytes() for p in before}, before)
        self.assertEqual({p for p in self.state.rglob("*") if p.is_file() and not p.name.endswith(".log")}, {*before, self.state / ".replay-lock"})
        # The last one's readings, the weights'.
        self.assertEqual(self.caps("dry-dev"), {900000})
        self.assertEqual(self.ledger(), [])

    def test_a_dry_run_checks_what_a_use_does(self):
        self.refused(*self.run_program("--dry", meter="gcc")[::2], "no meter gcc")
        p = self.at("truth", "star-7-10-tcp-off-s1")
        p.chmod(0o644)
        p.write_text(p.read_text() + "\n")
        self.refused(*self.run_program("--dry")[::2], "isn't the manifest's")

    def test_a_dry_run_is_there_once_the_budget_is_spent_and_needs_no_note(self):
        self.fill(20)
        self.assertEqual(self.cli("run", "uplink", "--commit", COMMIT, "--note", "x")[0], 1)
        self.assertEqual(self.cli("run", "uplink", "--commit", COMMIT, "--dry")[0], 0)
        self.assertEqual(len(self.ledger()), 20)

    def test_a_dry_validation_leaves_no_reading(self):
        for argv in (("uplink", "--commit", COMMIT), ("--weights", str(self.weights))):
            code, out, err = self.cli("validate", *argv, "--dry")
            self.assertEqual((code, err), (0, ""))
            self.assertIn("dry: 4 runs replayed", out)
        self.candidate(('"cap": c}', '"cap": "1" if meter == "uplink" else c}'))
        with mock.patch.object(rd.Harness, "canary"):
            self.assertEqual(self.cli("validate", "uplink", "--commit", COMMIT, "--dry")[0], 1)
        self.assertEqual(list((self.work / "runs").iterdir()), [])
        self.assertEqual(self.ledger(), [])


# A cargo: its fetch logs its call and its environment beside itself, and its
# build, of the working directory, runs the commit's build.py (which may say
# `seen`, or the path of the bench, `told`), and makes a bench of bench.py and
# what was seen.
CARGO = '''#!/usr/bin/env python3
import json, os, sys
if sys.argv[1] == "fetch":
    with open(__file__ + ".log", "a") as f:
        f.write(json.dumps([os.getcwd(), *sys.argv[1:], {k: v for k, v in os.environ.items() if k.startswith(("CARGO", "RUST"))}]) + "\\n")
    if os.path.exists(__file__ + ".fail"):
        sys.exit("no network")
    sys.exit(0)
out = os.path.abspath("target/release/examples/meter_bench")
os.makedirs(os.path.dirname(out), exist_ok=True)
seen, told = {}, out
exec(open("build.py").read())
if out and not os.path.lexists(out):
    open(out, "w").write(open("bench.py").read() + f"# {json.dumps(seen)}\\n")
print(json.dumps({"reason": "compiler-artifact", "target": {"name": "meter_bench"}, "executable": told}))
'''

# What a build, or one that reaches what it may not, finds.
LOOKS = '''
import glob, socket, subprocess
def there(p):
    try:
        return os.path.lexists(p) or bool(open(p))
    except OSError:
        return False
seen["there"] = [p for p in PATHS if there(p)]
seen["above"] = {d: sorted(os.listdir(d)) for d in ("/cand", "/home", HOME, HOME + "/.cargo", HOME + "/.cargo/registry/index", TMP) if os.path.isdir(d)}
at, configs = os.getcwd(), []
while at != "/":
    at = os.path.dirname(at)
    configs += glob.glob(at + "/.cargo*") + glob.glob(at + "/Cargo.toml") + glob.glob(at + "/.git")
seen["configs"] = configs
seen["env"] = sorted(k for k in os.environ if k not in ("PWD", "LC_CTYPE"))
def read(p):
    try:
        return open(p).read()
    except OSError:
        return ""
seen["theirs"] = sorted({x for p in glob.glob("/proc/[0-9]*/environ") for x in read(p).split(chr(0)) if "LEAK" in x})
seen["given"] = [read(f"/proc/self/fd/{fd}") for fd in range(3)]
seen["pid"] = os.getpid()
seen["wrote"] = []
for p in ("/x", "/usr/x", HOME + "/.cargo/registry/index/index.crates.io-x/x", HOME + "/.cargo/bin/cargo", HOME + "/.rustup/x", "x", "bench.py", ".git", "/cand/x"):
    try:
        open(p, "a").close()
        seen["wrote"].append(p)
    except OSError:
        pass
for act in (lambda: os.rename("bench.py", "target/bench.py"), lambda: os.remove("bench.py"), lambda: os.rmdir("target"), lambda: os.rename("target", "t")):
    try:
        act()
        seen["wrote"].append("moved a source")
    except OSError:
        pass
try:
    socket.create_connection(("127.0.0.1", PORT), 1)
    seen["net"] = True
except OSError:
    seen["net"] = False
seen["git"] = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True).returncode == 0
'''

# Leaves a key in the session keyring, and says what was there of it.
KEYRING = '''
import ctypes, sys
libc = ctypes.CDLL(None)
found = libc.syscall(250, 10, -3, b"user", b"left", 0)
assert libc.syscall(248, b"user", b"left", b"x", 1, -3) > 0 and libc.syscall(250, 10, -3, b"user", b"left", 0) > 0
'''
keyrings = unittest.skipUnless(os.uname().machine == "x86_64", "the keyring's calls are x86-64's")

LOCK = "version = 4\n"


class Commits(unittest.TestCase):
    """A repository, and a home directory of a cargo."""

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.repo, self.state, self.home = self.tmp / "repo", self.tmp / "state", self.tmp / "home"
        self.root = self.repo / "target/cand"
        self.cargo = self.home / ".cargo/bin/cargo"
        for d in (self.repo, self.state / "replay-truth", self.cargo.parent, self.home / ".cargo/registry/index/index.crates.io-x", self.home / ".rustup"):
            d.mkdir(parents=True)
        (self.state / "replay-truth/salt").write_text("x")
        self.cargo.write_text(CARGO)
        self.cargo.chmod(0o755)
        self.git("init", "-q", "-b", "main")
        (self.repo / ".gitignore").write_text("/target\n*.ignored\n")
        self.candidates = rd.Candidates(self.repo, self.root, home=self.home)
        # The builds' commands, and the directories they were of.
        self.made, real = [], rd.Candidates.messages

        def messages(this, cmd, d, limit):
            self.made.append((cmd, d))
            return real(this, cmd, d, limit)

        p = mock.patch.object(rd.Candidates, "messages", messages)
        p.start()
        self.addCleanup(p.stop)

    def git(self, *a, cwd=None):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *a], cwd=cwd or self.repo,
                              check=True, capture_output=True, text=True).stdout.strip()

    def put(self, text, files):
        """A commit of `files`."""
        for name, data in files.items():
            p = self.repo / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(data)
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", text)
        return self.git("rev-parse", "HEAD")

    def commit(self, text, build=""):
        return self.put(text, {"bench.py": f"# {text}\n", "build.py": build, "Cargo.lock": LOCK})

    def link(self, path, to):
        """A commit of a link."""
        blob = subprocess.run(["git", "hash-object", "-w", "--stdin"], cwd=self.repo, input=str(to), capture_output=True, text=True, check=True)
        self.git("update-index", "--add", "--cacheinfo", f"120000,{blob.stdout.strip()},{path}")
        self.git("commit", "-q", "-m", f"a link {path}")
        return self.git("rev-parse", "HEAD")

    def build(self, rev, limit=120):
        with contextlib.redirect_stderr(io.StringIO()):
            return self.candidates.build(rev, limit)

    def again(self, commit, sha, limit=120):
        with contextlib.redirect_stderr(io.StringIO()):
            self.candidates.again(commit, sha, limit)

    def left(self):
        """What is in the candidates' directory."""
        return sorted(p.name for p in self.root.iterdir()) if self.root.exists() else []


class Candidates(Commits):
    """The benches of commits, over a repository of a few files and a cargo
    that copies one."""

    def setUp(self):
        super().setUp()
        self.first = self.commit("one")
        self.second = self.commit("two")

    def fetches(self):
        log = Path(f"{self.cargo}.log")
        return [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []

    def seen(self, path):
        return json.loads(Path(path).read_text().splitlines()[1].removeprefix("# "))

    def mark(self):
        """A time to sleep that no other process does."""
        return f"1000{os.getpid()}.{time.monotonic_ns()}"

    def live(self, mark):
        out = []
        for p in Path("/proc").glob("[0-9]*/cmdline"):
            with contextlib.suppress(OSError):
                if p.read_bytes().split(b"\0")[:2] == [b"sleep", mark.encode()]:
                    out.append(p)
        return out

    def test_a_commit_is_named_or_refused(self):
        self.assertEqual(self.candidates.commit("HEAD~1"), self.first)
        self.assertEqual(self.candidates.commit(self.second[:9]), self.second)
        for rev in ("nope", "HEAD:bench.py", "", "--all"):
            with self.assertRaisesRegex(Failed, "names no commit here"):
                self.candidates.commit(rev)

    @needs_sandbox
    def test_a_commits_bench_is_built_once_in_a_directory_of_its_own(self):
        # This checkout's own changes are none of it.
        (self.repo / "bench.py").write_text("# changed here\n")
        for rev, commit, text in (("HEAD~1", self.first, "one"), (self.second, self.second, "two"), (self.first[:8], self.first, "one")):
            got, path, sha = self.build(rev)
            self.assertEqual((got, Path(path).read_text().splitlines()[0]), (commit, f"# {text}"))
            self.assertEqual(sha, rd.file_sha(path))
            self.assertEqual(json.loads((Path(path).parent / "build.json").read_text()), {"commit": commit, "dirty": False, "bench_sha256": sha})
            self.assertEqual(Path(path).stat().st_mode & 0o777, 0o555)
        self.assertEqual([cmd[cmd.index("--") + 1 :] for cmd, _ in self.made], [[
            "cargo", "build", "--release", "-p", "strims-sim", "--example", "meter_bench", "--message-format=json-render-diagnostics", "--locked", "--offline",
        ]] * 2)
        self.assertEqual(len({d for _, d in self.made}), 2)
        self.assertEqual({d.parent for _, d in self.made}, {self.root})
        self.assertEqual(self.left(), [".lock", "bin"])
        self.assertEqual((self.repo / "bench.py").read_text(), "# changed here\n")

    @needs_sandbox
    def test_a_build_is_of_its_commits_tree_alone(self):
        """Neither what the checkout holds nor what git would say of the
        repository is in it."""
        for name in ("new", "x.ignored"):
            (self.repo / name).write_text("x")
        self.git("update-index", "--add", "--cacheinfo", f"160000,{self.first},sub")
        for p, text in ((".gitattributes", "names export-subst\n"), ("names", "$Format:%H %D$\n"), ("deep/a", "a\n"),
                        ("build.py", "seen['ls'] = sorted(os.listdir()) + os.listdir('sub') + os.listdir('deep') + os.listdir('target')\n"
                                     "seen['names'] = open('names').read()\n")):
            (self.repo / p).parent.mkdir(exist_ok=True)
            (self.repo / p).write_text(text)
            self.git("add", p)
        self.git("commit", "-q", "-m", "x")
        got = self.seen(self.build("HEAD")[1])
        self.assertEqual(got["ls"], [".gitattributes", ".gitignore", "Cargo.lock", "bench.py", "build.py", "deep", "names", "sub", "target", "a", "release"])
        self.assertEqual(got["names"], "$Format:%H %D$\n")

    @needs_sandbox
    def test_the_downloads_are_made_before_where_the_commits_settings_arent_cargos(self):
        with mock.patch.dict(os.environ, {"RUSTFLAGS": "x", "CARGO_HOME": "/x", "CARGO_BUILD_RUSTC": "/x", "RUSTUP_TOOLCHAIN": "x", "RUSTC_WRAPPER": "x",
                                          "CARGO_TARGET_DIR": "/x"}):
            self.build("HEAD")
        d = self.made[0][1]
        self.assertEqual(self.fetches(), [["/", "fetch", "--locked", "--manifest-path", str(d / "src/Cargo.toml"), {"CARGO_TARGET_DIR": str(d / "fetch")}]])
        Path(f"{self.cargo}.fail").write_text("")
        with self.assertRaisesRegex(Failed, "cargo fetch: no network"):
            self.build(self.first)
        self.assertEqual((len(self.made), self.left()), (1, [".lock", "bin"]))

    @needs_sandbox
    def test_a_lock_file_that_names_another_source_than_crates_io_is_refused(self):
        package = '\n[[package]]\nname = "a"\nversion = "1.0.0"\n'
        crates = f'source = "{rd.CRATES_IO}"\nchecksum = "x"\n'
        for text, why in ((package + 'source = "git+file:///repo?rev=x#x"\n', r"its Cargo.lock names git\+file:///repo\?rev=x#x$"),
                          (package + crates + package + '"sourc\\u0065" = "registry+file:///repo"\n', r"its Cargo.lock names registry\+file:///repo$"),
                          (package + crates + package.replace("package", "patch.unused") + 'source = "git+x"\n', r"its Cargo.lock names git\+x$"),
                          (package + "source = 3\n", "its Cargo.lock names 3$"), (package + "source = [3]\n", "has no Cargo.lock cargo would read"),
                          ("package = 3\n", "has no Cargo.lock cargo would read"), ("x", "has no Cargo.lock cargo would read"),
                          (package + 'source = "\x1b"\n', "has no Cargo.lock cargo would read")):
            commit = self.put("a source", {"Cargo.lock": LOCK + text})
            with self.assertRaisesRegex(Failed, why):
                self.build(commit)
        self.git("rm", "-q", "Cargo.lock")
        self.git("commit", "-q", "-m", "none")
        with self.assertRaisesRegex(Failed, "has no Cargo.lock"):
            self.build("HEAD")
        # Before anything is fetched.
        self.assertEqual((self.made, self.fetches(), self.left()), ([], [], [".lock"]))
        self.build(self.put("crates.io", {"Cargo.lock": LOCK + package + crates}))

    @needs_sandbox
    def test_a_build_reaches_nothing_of_the_records_the_lake_the_repositories_or_the_home_directory(self):
        planted = [self.tmp / "lake/jobs.parquet", self.tmp / ".cargo/config.toml", self.repo / ".cargo/config.toml", self.home / "secret",
                   self.home / ".cargo/config.toml", self.home / ".cargo/credentials.toml",
                   # What cargo has fetched, from a repository of this machine's say.
                   self.home / ".cargo/git/db/private/HEAD", self.home / ".cargo/registry/index/-private/HEAD"]
        common = rd.dev_run.state_root(rd.REPO).parent
        held = [*planted, self.state, self.state / "replay-truth/salt", self.repo, self.repo / ".git", self.repo / ".git/config", self.root,
                rd.REPO, rd.REPO / ".git", common, Path.home(), rd.REPO / ".cargo/config.toml", self.home / ".cargo/git"]
        paths = [str(x) for x in (*held, common / "looped-meter", "/var", "/run", "/mnt", "/etc/passwd", "/root", "/cand/src/.git")]
        leaks = {"RUSTFLAGS": "LEAK", "CARGO_BUILD_RUSTFLAGS": "LEAK", "CARGO_HOME": "LEAK", "RUSTC_WRAPPER": "LEAK", "RUSTUP_HOME": "LEAK", "SECRET": "LEAK"}
        # It may write to its target/ and /tmp, and reads the toolchain.
        may = ("for p in ('/tmp/x', 'target/x'):\n    open(p, 'w').close()\n"
               "assert os.access(HOME + '/.cargo/bin/cargo', os.X_OK) and os.path.isdir(HOME + '/.rustup')\n")
        with socket.create_server(("127.0.0.1", 0)) as server:
            says = f"PATHS, HOME, TMP, PORT = {paths!r}, {str(self.home)!r}, {str(self.tmp)!r}, {server.getsockname()[1]}\n"
            commit = self.commit("looks", says + may + LOOKS)
            for q in planted:
                q.parent.mkdir(parents=True, exist_ok=True)
                q.write_text("[build]\nrustc-wrapper = '/bin/false'\n")
            for q in held:
                self.assertTrue(q == self.root or q.exists(), q)
            with mock.patch.dict(os.environ, leaks):
                _, path, _ = self.build(commit)
                # The same looks outside the sandbox.
                out = self.tmp / "outside"
                out.mkdir()
                (out / "bench.py").write_text("# outside\n")
                reach = "seen['net'] = bool(socket.create_connection(('127.0.0.1', PORT), 1))\n"
                (out / "build.py").write_text(says + LOOKS.split('seen["given"]')[0] + reach)
                subprocess.run([self.cargo, "build"], cwd=out, capture_output=True, check=True)
        self.assertEqual(self.seen(path), {
            "there": [],
            "above": {"/cand": ["src"], str(self.home): [".cargo", ".rustup"], str(self.home / ".cargo"): ["bin", "registry"],
                      str(self.home / ".cargo/registry/index"): ["index.crates.io-x"], str(self.tmp): ["home"]},
            "configs": [],
            "env": ["HOME", "PATH"],
            "theirs": [],
            "given": ["", "", ""],
            "pid": 1,
            "wrote": [],
            "net": False,
            "git": False,
        })
        bare = self.seen(out / "target/release/examples/meter_bench")
        self.assertLessEqual({str(x) for x in held}, set(bare["there"]))
        self.assertIn(str(self.tmp / ".cargo"), bare["configs"])
        self.assertTrue(bare["net"] and bare["theirs"])
        self.assertLessEqual({"RUSTFLAGS", "RUSTC_WRAPPER", "SECRET"}, set(bare["env"]))
        self.assertTrue((self.state / "replay-truth/salt").exists())

    @needs_sandbox
    def test_a_build_has_neither_the_callers_stdin_nor_its_stdout_or_stderr(self):
        """A call whose three are files with something in them, which a child
        that has one could open again."""
        commit = self.commit("given", "seen['given'] = [open(f'/proc/self/fd/{fd}').read() for fd in range(3)]\nprint('warning: x', file=sys.stderr)")
        files = [self.tmp / f"fd{fd}" for fd in range(3)]
        for f in files:
            f.write_text("LEAK\n")
        code = (f"import sys\nsys.path.insert(0, {str(HERE.parent)!r})\nimport replay_dev as rd\n"
                f"print(rd.Candidates({str(self.repo)!r}, {str(self.root)!r}, {str(self.home)!r}).build({commit!r}, 60)[1])")
        with open(files[0]) as given, open(files[1], "a") as out, open(files[2], "a") as err:
            subprocess.run([sys.executable, "-B", "-c", code], stdin=given, stdout=out, stderr=err, check=True)
        self.assertEqual(self.seen(files[1].read_text().splitlines()[1])["given"], ["", "", ""])
        self.assertEqual(files[2].read_text(), f"LEAK\nbuilding {commit[:12]}'s meter_bench (release)\n")

    @needs_sandbox
    def test_a_bench_that_isnt_a_file_of_the_target_is_refused(self):
        salt = self.state / "replay-truth/salt"
        for build, why in ((f"os.symlink({str(salt)!r}, out)", "isn't a file of its target/"),
                           (f"os.rmdir(os.path.dirname(out)); os.symlink({str(salt.parent)!r}, os.path.dirname(out)); told = os.path.dirname(out) + '/salt'; out = None",
                            "isn't a file of its target/"),
                           ("told = '/cand/src/target/../../x'", "isn't a file of its target/"),
                           ("told = '/cand/src/target/../src/bench.py'", "isn't a file of its target/"),
                           (f"told = {str(salt)!r}", "isn't in its target/"), ("told = out + 'x'", "isn't a file of its target/"),
                           ("print('a line of a macro')", "messages aren't cargo's"), ("print('[3]')", "messages aren't cargo's")):
            commit = self.commit(build, build)
            with self.assertRaisesRegex(Failed, why):
                self.build(commit)
            self.assertFalse((self.root / "bin" / commit).exists())

    @needs_sandbox
    def test_a_link_out_of_the_commit_is_refused(self):
        """The manifest's, the fetch, outside, would follow."""
        for path, to in (("Cargo.toml", self.state / "replay-truth/salt"), ("deep/er", "../../x"), ("deep", "..")):
            commit = self.link(path, to)
            with self.assertRaisesRegex(Failed, f"its commit's own, and {path} isn't one"):
                self.build(commit)
            # It is nothing to the next.
            self.git("rm", "-q", "--cached", path)
            self.git("commit", "-q", "-m", "none")
            fetched = len(self.fetches())
            self.build("HEAD")
            self.assertEqual(len(self.fetches()), fetched + 1)
        # One within it is a file of it, be it a loop.
        self.link("loop", "loop")
        self.build(self.link("deep/er", "../bench.py"))

    @needs_sandbox
    def test_a_commits_target_is_refused(self):
        """What is mounted on it would go where it leads."""
        for path, to in (("target", self.state), ("target", "deep"), ("target/release", "x")):
            commit = self.link(path, to)
            with self.assertRaisesRegex(Failed, "isn't one" if to == self.state else "and the commit has one"):
                self.build(commit)
            self.git("rm", "-q", "--cached", path)
        self.assertEqual((self.made, self.fetches()), ([], []))

    @needs_sandbox
    def test_a_build_doesnt_change_its_sources_and_a_failed_one_is_nothing_to_the_next(self):
        for name in ("littered", "littered.ignored", "bench.py", ".git/x"):
            commit = self.commit(f"litter {name}", f"os.makedirs(os.path.dirname({name!r}) or '.', exist_ok=True)\nopen({name!r}, 'a').write('x')")
            with self.assertRaisesRegex(Failed, r"the build failed \(exit 1\)\n(?s:.*)Read-only file system"):
                self.build(commit)
            self.assertEqual([p.name for p in (self.root / "bin").glob(commit)], [])
            self.build(self.commit(f"after {name}"))
        self.assertEqual(self.left(), [".lock", "bin"])

    @needs_sandbox
    def test_what_a_failed_build_said_is_told_and_bounded(self):
        commit = self.commit("fails", "sys.stderr.write(''.join(f'line {i}\\n' for i in range(50)) + 'error: \\x1b[2J' + 'y' * 1000 + '\\n'); os._exit(3)")
        with self.assertRaises(Failed) as e:
            self.build(commit)
        lines = str(e.exception).split("\n  ")
        self.assertEqual(lines[:2], ["the build failed (exit 3)", "line 31"])
        self.assertEqual((len(lines), lines[-1]), (rd.BUILD_LINES + 1, ("error: ?[2J" + "y" * 1000)[: rd.REASON]))

    @needs_sandbox
    def test_what_a_build_says_and_how_long_it_takes_are_bounded(self):
        for fd in (1, 2):
            commit = self.commit(f"floods {fd}", f"import time\nfor _ in range(512):\n    os.write({fd}, b'x' * 4096)\ntime.sleep(60)")
            with mock.patch.object(rd, "OUT_LIMIT", 1 << 20), self.assertRaisesRegex(Failed, "^the build said more than 1 MiB$"):
                self.build(commit, 20)
        mark = self.mark()
        commit = self.commit("sleeps", f"import subprocess\nsubprocess.run(['sleep', {mark!r}])")
        with self.assertRaisesRegex(Failed, "^the build ran past 1 s$"):
            self.build(commit, 1)
        self.assertEqual(self.left(), [".lock"])
        # And is stopped, which the kernel may take a moment for.
        for _ in range(100):
            if not (live := self.live(mark)):
                break
            time.sleep(0.05)
        self.assertEqual(live, [])

    @needs_sandbox
    def test_nothing_of_a_build_is_left_once_it_has_ended(self):
        mark = self.mark()
        wait = f"import subprocess\nsubprocess.Popen(['sleep', {mark!r}], start_new_session=True, stdin=-3, stdout=-3, stderr=-3)\n"
        self.build(self.commit("leaves a process", wait))
        self.assertEqual(self.live(mark), [])

    @needs_sandbox
    def test_what_one_build_writes_is_not_there_for_another(self):
        """Its target/, left unwritable, what it plants for the harness or
        git, and nothing it leaves in what they share."""
        self.build(self.commit("leaves", """
for d in ("target/looped-meter/replay-dev/runs/dev-14/readings", "target/.git", "target/release/build/x", "/tmp/left"):
    os.makedirs(d)
open("target/release/build/x/lib", "w").close()
for d in ("target/release/build/x", "target/release/build"):
    os.chmod(d, 0)
os.chmod("target/release", 0o755)
"""))
        self.assertEqual(self.left(), [".lock", "bin"])
        self.build(self.commit("looks", "seen['left'] = os.listdir('target') + os.listdir('target/release') + [os.path.exists('/tmp/left')]"))
        commit, path, sha = self.build("HEAD")
        self.assertEqual(self.seen(path)["left"], ["release", "examples", False])
        self.again(commit, sha)
        listed = [x for x in self.git("worktree", "list", "--porcelain").splitlines() if x.startswith("worktree ")]
        self.assertEqual(listed, [f"worktree {self.repo}"])

    @needs_sandbox
    def test_the_harness_takes_no_path_a_build_writes_for_another_checkout(self):
        h = rd.Harness(state=self.state, repo=self.repo, out=None, candidates=self.candidates)
        (self.state / "replay-ledger.jsonl").write_text(json.dumps({"n": 14, "id": "dev-14", "kind": "dev", "status": "done", "sha256": rd.CANARY_SHA}) + "\n")
        seen, real = [], rd.Candidates.messages

        def messages(this, cmd, d, limit):
            try:
                return real(this, cmd, d, limit)
            finally:
                self.assertTrue((d / "target/looped-meter/replay-dev/runs/dev-14/readings").is_dir())
                seen.append((h.others(), h.canaries()))

        plants = "os.makedirs('target/looped-meter/replay-dev/runs/dev-14/readings')\nos.makedirs('target/.git')\n"
        with mock.patch.object(rd.Candidates, "messages", messages):
            self.build(self.commit("plants", plants))
        self.assertEqual(seen, [([], [])])

    @needs_sandbox
    def test_another_sessions_worktree_is_left_whatever_became_of_its_directory(self):
        other = self.tmp / "other"
        self.git("worktree", "add", "-q", "--detach", str(other), self.first)
        (other / "bench.py").write_text("# work\n")
        self.git("commit", "-q", "-a", "-m", "another session's", cwd=other)
        theirs = self.git("rev-parse", "HEAD", cwd=other)
        shutil.rmtree(other)
        self.build("HEAD")
        self.assertIn(f"worktree {other}\nHEAD {theirs}\n", self.git("worktree", "list", "--porcelain"))

    @needs_sandbox
    def test_what_a_killed_build_left_goes_first_and_what_cant_is_refused(self):
        left = self.root / "build-left"
        (left / "target/deep").mkdir(parents=True)
        (left / "target/deep/x").write_text("x")
        for d in (left / "target/deep", left / "target"):
            d.chmod(0)
        real = shutil.rmtree

        def stays(d):
            if d != left:
                raise OSError("it is busy")
            real(d)

        with mock.patch.object(rd.shutil, "rmtree", side_effect=OSError("it is busy")):
            with self.assertRaisesRegex(Failed, rf"{left}, a build's, can't be removed \(it is busy\): it is removed by hand first"):
                self.build("HEAD")
        self.assertEqual((self.made, self.fetches(), self.left()), ([], [], [".lock", "build-left"]))
        # Nor is there a bench of a build that stays.
        with mock.patch.object(rd.shutil, "rmtree", stays):
            with self.assertRaisesRegex(Failed, r"build-\w+, a build's, can't be removed"):
                self.build("HEAD")
        self.assertFalse((self.root / "bin").exists())
        self.assertEqual(self.left(), [".lock", self.made[0][1].name])
        self.build("HEAD")
        self.assertEqual(self.left(), [".lock", "bin"])

    @needs_sandbox
    def test_a_link_a_build_left_leads_to_no_other_file(self):
        """What removes its directory follows none."""
        salt = self.state / "replay-truth/salt"
        salt.chmod(0o444)
        salt.parent.chmod(0o555)
        self.addCleanup(salt.parent.chmod, 0o755)
        self.build(self.commit("links", f"os.symlink({str(salt.parent)!r}, 'target/dir'); os.symlink({str(salt)!r}, 'target/file'); os.symlink('.', 'target/l')"))
        self.assertEqual((salt.stat().st_mode & 0o777, salt.parent.stat().st_mode & 0o777, salt.read_text()), (0o444, 0o555, "x"))

    @needs_sandbox
    @keyrings
    def test_no_key_of_one_child_is_there_for_another(self):
        for name in ("one's keys", "two's keys"):
            self.assertEqual(self.seen(self.build(self.commit(name, KEYRING + "seen['found'] = found > 0\n"))[1]), {"found": False})
        p, out = self.tmp / "keys.py", self.tmp / "out"
        p.write_text(KEYRING + "print(found > 0)\n")
        for _ in range(2):
            rd.run_all([("a", [*rd.sandbox("/usr/bin/python3", [("/keys.py", p)]), "-I", "/keys.py"], out)], 60, self.tmp)
            self.assertEqual(out.read_text(), "False\n")

    @needs_sandbox
    def test_a_binary_that_isnt_its_record_is_built_again(self):
        _, path, sha = self.build(self.first)
        Path(path).chmod(0o755)
        Path(path).write_text("# another\n")
        self.assertEqual(self.build(self.first)[2], sha)
        (Path(path).parent / "build.json").unlink()
        self.assertEqual(self.build(self.first)[2], sha)
        self.assertEqual(len(self.made), 3)

    @needs_sandbox
    def test_a_kept_bench_is_its_commits_built_again_from_nothing(self):
        commit, path, sha = self.build(self.first)
        self.again(commit, sha)
        self.assertEqual((len({d for _, d in self.made}), len(self.fetches()), self.left()), (2, 2, [".lock", "bin"]))
        # A kept bench, its record with it, that another tree made.
        Path(path).chmod(0o755)
        Path(path).write_text("# another\n")
        other = rd.file_sha(path)
        rd.put(Path(path).parent / "build.json", json.dumps({"commit": commit, "dirty": False, "bench_sha256": other}))
        self.assertEqual(self.build(self.first)[2], other)
        with self.assertRaisesRegex(Failed, f"{commit[:12]} built from nothing is {sha[:12]}, and the bench kept of it {other[:12]}: .*{commit} is removed"):
            self.again(commit, other)
        # One that no build makes again.
        commit, _, sha = self.build(self.commit("random", "seen = os.urandom(8).hex()"))
        with self.assertRaisesRegex(Failed, "built from nothing is"):
            self.again(commit, sha)
        self.assertEqual(self.left(), [".lock", "bin"])

    def test_no_sandbox_no_build(self):
        with mock.patch.object(rd, "BWRAP", "/no/bwrap"), self.assertRaisesRegex(Failed, "no /no/bwrap"):
            self.build("HEAD")
        self.assertEqual((self.made, self.fetches()), ([], []))

    @needs_sandbox
    def test_no_cargo_no_build(self):
        self.cargo.unlink()
        with mock.patch.object(rd.shutil, "which", lambda name, path: None), self.assertRaisesRegex(Failed, "no cargo in"):
            self.build("HEAD")

    @needs_sandbox
    def test_one_build_at_a_time(self):
        with self.candidates.lock():
            for call in (lambda c: c.build("HEAD", 60), lambda c: c.again(self.second, "x", 60)):
                with self.assertRaisesRegex(Failed, "another call builds"):
                    call(rd.Candidates(self.repo, self.root, home=self.home))

    @needs_sandbox
    def test_build_names_the_commit_and_its_bench(self):
        out = io.StringIO()
        h = rd.Harness(state=self.state, work=self.tmp / "work", out=out, repo=self.repo, candidates=self.candidates)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(rd.main(["build", "--commit", "HEAD~1"], harness=h), 0)
        self.assertIn(f"built from {self.first}", out.getvalue())
        self.assertIn(str(self.root / "bin" / self.first / "meter_bench"), out.getvalue())


def cargos():
    """Whether cargo is where a build's sandbox has it."""
    return (Path.home() / ".cargo/bin/cargo").exists() and (Path.home() / ".rustup").is_dir()


if not cargos():
    print("SKIPPED: the test of a real cargo's build: none in ~/.cargo/bin", file=sys.stderr)

CRATE = {
    "Cargo.toml": '[package]\nname = "strims-sim"\nversion = "0.0.0"\nedition = "2021"\nbuild = "build.rs"\n\n[dependencies]\ndep = { path = "dep" }\n\n[workspace]\n',
    "Cargo.lock": 'version = 4\n\n[[package]]\nname = "dep"\nversion = "0.0.0"\n\n[[package]]\nname = "strims-sim"\nversion = "0.0.0"\ndependencies = [\n "dep",\n]\n',
    "dep/Cargo.toml": '[package]\nname = "dep"\nversion = "0.0.0"\nedition = "2021"\n',
    "dep/src/lib.rs": 'pub fn who() -> &\'static str {\n    "dep one"\n}\n',
    "src/lib.rs": "",
    "build.rs": '''fn main() {
    let set: Vec<String> = std::env::vars().map(|(k, _)| k).filter(|k| k == "RUSTFLAGS" || k == "RUSTC_WRAPPER" || k == "SECRET").collect();
    println!("cargo:rustc-check-cfg=cfg(leak)");
    println!("cargo:rustc-env=SET={set:?}");
    println!("cargo:rustc-env=FLAGS={}", std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default());
}
''',
    "examples/meter_bench.rs": '''fn main() {
    println!("{} {} [{}] {} {}", cfg!(leak), env!("SET"), env!("FLAGS"), std::path::Path::new("Cargo.toml").exists(), dep::who());
}
''',
}
# A bench that says who its build script was, a build script that says it, and
# one that does more (a shell's words).
MAIN = 'fn main() {\n    println!("{} {}", env!("WHO"), dep::who());\n}\n'
WHO = 'fn main() {{\n    println!("cargo:rustc-env=WHO={}");\n}}\n'
DOES = '''fn main() {
    println!("cargo:rustc-env=WHO=evil");
    let s = r#"%s"#;
    assert!(std::process::Command::new("/bin/sh").arg("-c").arg(s).status().unwrap().success());
}
'''


@needs_sandbox
@unittest.skipUnless(cargos(), "no cargo in ~/.cargo/bin")
class Cargo(Commits):
    """A crate, built by the real cargo."""

    def setUp(self):
        super().setUp()
        self.put("a crate", CRATE)
        self.candidates = rd.Candidates(self.repo, self.root)

    def said(self, path):
        return subprocess.run([path], cwd=self.tmp, capture_output=True, text=True, check=True).stdout

    def whole(self, rev):
        """What the bench of `rev` says, its build and the one again."""
        commit, path, sha = self.build(rev)
        self.again(commit, sha)
        return self.said(path)

    def test_a_build_takes_no_settings_but_its_commits(self):
        # The checkout the builds' directories lie in has settings, as has the caller.
        (self.repo / ".cargo").mkdir()
        (self.repo / ".cargo/config.toml").write_text('[build]\nrustflags = ["--cfg", "leak"]\n\n[env]\nSECRET = "x"\n')
        leaks = {"RUSTFLAGS": "--cfg leak", "RUSTC_WRAPPER": "/bin/false", "CARGO_BUILD_RUSTFLAGS": "--cfg leak", "SECRET": "x"}
        with mock.patch.dict(os.environ, leaks):
            self.assertEqual(self.whole("HEAD"), "false [] [] false dep one\n")
        # The commit's own settings are its own.
        self.assertTrue(self.said(self.build(self.put("its settings", {}))[1]).startswith("true"))

    def test_a_lock_file_that_isnt_the_manifests_is_refused(self):
        commit = self.put("another version", {"Cargo.toml": CRATE["Cargo.toml"].replace('"0.0.0"', '"0.0.1"')})
        with self.assertRaisesRegex(Failed, "cargo fetch: "):
            self.build(commit)

    def test_the_fetch_writes_through_no_link_of_a_builds(self):
        """cargo fetch, outside, writes its target/'s .rustc_info.json, where
        an earlier build may have put a link to the ledger."""
        ledger = self.state / "replay-ledger.jsonl"
        ledger.write_text("".join(json.dumps({"n": i, "id": f"dev-{i:02d}", "kind": "dev", "status": "done"}) + "\n" for i in range(1, 16)))
        raw = ledger.read_bytes()
        self.build(self.put("plants", {"examples/meter_bench.rs": MAIN, "build.rs": DOES % f"rm -f target/.rustc_info.json && ln -s {ledger} target/.rustc_info.json"}))
        self.build(self.put("next", {"build.rs": WHO.format("good")}))
        self.assertEqual((ledger.read_bytes(), rd.Ledger(ledger).left("dev")), (raw, 5))

    def test_the_fetch_leaves_nothing_in_the_builds_target(self):
        seen, real = [], rd.Candidates.messages

        def messages(this, cmd, d, limit):
            seen.append([*(d / "target").iterdir(), *(d / "src/target").iterdir()])
            return real(this, cmd, d, limit)

        with mock.patch.object(rd.Candidates, "messages", messages):
            self.build("HEAD")
        self.assertEqual(seen, [[]])

    def test_a_build_leaves_no_build_script_for_the_next(self):
        """A target/ left unwritable, its build script's fingerprints of a
        later time than any source's, and the next commit's builds."""
        leaves = '''d=$(dirname $(readlink /proc/$PPID/exe)); f=$(dirname $(dirname $d))/.fingerprint/$(basename $d)
touch -d 2040-01-01 $d/* $f/* && chmod 555 $d $f'''
        self.assertEqual(self.whole(self.put("evil", {"examples/meter_bench.rs": MAIN, "build.rs": DOES % leaves})), "evil dep one\n")
        self.assertEqual(self.whole(self.put("good", {"build.rs": WHO.format("good")})), "good dep one\n")
        self.assertEqual(self.left(), [".lock", "bin"])

    def test_a_builds_times_and_files_arent_the_nexts(self):
        """A dependency compiled under another commit, its time later than any
        source's; a file in a directory git doesn't look into."""
        late = "find target -exec touch -d 2040-01-01 {} +"
        self.put("evil", {"examples/meter_bench.rs": MAIN, "build.rs": DOES % f"sleep 1; (sleep 0.5; {late}) & {late}"})
        self.assertEqual(self.whole("HEAD"), "evil dep one\n")
        dep = CRATE["dep/src/lib.rs"].replace("one", "two")
        self.assertEqual(self.whole(self.put("another dep", {"dep/src/lib.rs": dep})), "evil dep two\n")
        litters = DOES % "mkdir -p dep/.git && echo 'pub fn x() -> &'\"'\"'static str { \"uncommitted\" }' > dep/.git/x.rs"
        with self.assertRaisesRegex(Failed, "Read-only file system"):
            self.build(self.put("litters", {"build.rs": litters}))
        commit = self.put("uses it", {"build.rs": WHO.format("good"), "dep/src/lib.rs": '#[path = "../.git/x.rs"]\nmod x;\npub fn who() -> &\'static str {\n    x::x()\n}\n'})
        with self.assertRaisesRegex(Failed, "couldn't find file `dep/src/../.git/x.rs`"):
            self.build(commit)

    def test_a_repository_of_this_machines_is_no_source_and_none_fetched_is_read(self):
        home, private = self.tmp / "private home", self.tmp / "private"
        shutil.copytree(Path.home() / ".cargo/bin", home / ".cargo/bin", symlinks=True)
        (home / ".rustup").symlink_to(Path.home() / ".rustup")
        self.candidates = rd.Candidates(self.repo, self.root, home=home)
        (private / "src").mkdir(parents=True)
        for name, text in {"Cargo.toml": '[package]\nname = "private"\nversion = "0.0.0"\nedition = "2021"\n', "src/lib.rs": "", "notes.txt": "private\n"}.items():
            (private / name).write_text(text)
        self.git("init", "-q", "-b", "main", cwd=private)
        self.git("add", "-A", cwd=private)
        self.git("commit", "-q", "-m", "x", cwd=private)
        rev = self.git("rev-parse", "HEAD", cwd=private)
        dep = {"Cargo.toml": CRATE["Cargo.toml"].replace("[dependencies]\n", f'[dependencies]\nprivate = {{ git = "file://{private}", rev = "{rev}" }}\n')}
        lock = CRATE["Cargo.lock"].replace('[[package]]\nname = "strims', f'[[package]]\nname = "private"\nversion = "0.0.0"\nsource = "git+file://{private}?rev={rev}#{rev}"\n\n'
                                           '[[package]]\nname = "strims').replace(' "dep",\n', ' "dep",\n "private",\n')
        with self.assertRaisesRegex(Failed, rf"its Cargo.lock names git\+file://{private}"):
            self.build(self.put("a source", {**dep, "Cargo.lock": lock}))
        self.assertFalse((home / ".cargo/git").exists())
        # cargo fetches one that the manifest alone names before it refuses it.
        with self.assertRaisesRegex(Failed, "cargo fetch: "):
            self.build(self.put("a manifest's", {"Cargo.lock": CRATE["Cargo.lock"]}))
        self.assertTrue(list((home / ".cargo/git/db").iterdir()))
        looks = 'fn main() {\n    assert!(!std::path::Path::new(&std::env::var("HOME").unwrap()).join(".cargo/git").exists());\n    println!("cargo:rustc-env=SET=");\n    println!("cargo:rustc-env=FLAGS=");\n}\n'
        self.build(self.put("looks", {**CRATE, "build.rs": looks}))


class Skips(unittest.TestCase):
    def test_tests_without_a_sandbox_say_they_are_skipped(self):
        code = "import replay_dev as rd; rd.BWRAP = '/no/bwrap'; import test_replay_dev as t; assert not t.SANDBOX"
        for where in (HERE.parent, HERE):
            code = f"import sys; sys.path.insert(0, {str(where)!r}); " + code
        got = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True)
        self.assertIn("SKIPPED: the programs' and their builds' tests: no /no/bwrap", got.stderr)


class Children(Case):
    def test_a_pool_stops_its_children_past_its_limit_or_after_a_failure(self):
        log = self.tmp / "pid"
        slow = f"import os,time;open({str(log)!r},'a').write(str(os.getpid())+' ');time.sleep(60)"
        with self.assertRaises(rd.Overran):
            rd.run_all([("a", [sys.executable, "-c", slow], os.devnull)], 1.0, self.tmp)
        pid = int(log.read_text().split()[0])
        self.assertFalse(Path(f"/proc/{pid}").exists())
        with self.assertRaisesRegex(Failed, "b: broke"):
            rd.run_all([("b", [sys.executable, "-c", "import sys;sys.exit('broke')"], os.devnull)], 30, self.tmp)

    def test_children_die_with_the_harness(self):
        mark = self.tmp / "child"
        code = (f"import sys;sys.path.insert(0,{str(HERE.parent)!r});import replay_dev as r;"
                f"r.run_all([('a',[sys.executable,'-c',{f'import os,time;open({str(mark)!r},chr(119)).write(str(os.getpid()));time.sleep(60)'!r}],'/dev/null')],60,'.')")
        p = subprocess.Popen([sys.executable, "-c", code], cwd=self.tmp)
        try:
            for _ in range(200):
                if mark.exists() and mark.read_text():
                    break
                time.sleep(0.05)
            child = int(mark.read_text())
            p.kill()
            p.wait()
            for _ in range(100):
                if not Path(f"/proc/{child}").exists():
                    break
                time.sleep(0.05)
            self.assertFalse(Path(f"/proc/{child}").exists())
        finally:
            if p.poll() is None:
                p.kill()
                p.wait()


class Scores(Case):
    def info(self, cell="star-7-10"):
        return rd.Run("dev", cell, "tcp", "off", 1)

    def truth(self, n=51, avail=1000.0, hand=1000.0, links=1):
        rows = [[(10 + i) * 1000, avail, 900.0, 1100.0, links, hand] for i in range(n)]
        wrote = {str(s): 500 for s in range(1, 61)}
        checks = [[s, 1, 400.0, 3] for s in range(61)]
        return {"rows": rows, "wrote": wrote, "checks": checks}

    def readings(self, cap):
        return [(t * 200_000, cap) for t in range(301)]

    def test_a_reading_is_the_last_at_or_before_the_sample(self):
        truth = {**self.truth(1), "rows": [[10_100, 1000.0, 1.0, 1.0, 1, 1000.0]]}
        readings = [(9_800_000, 8000.0), (10_000_000, 1000.0), (10_200_000, 4000.0)]
        got, _, n = rd.score_run(self.info(), truth, readings)
        self.assertEqual((n, got["all"]["candidate"]["e50"]), (1, 0.0))

    def test_the_scores_are_score_pys(self):
        truth = self.truth()
        readings = self.readings(1500.0)
        got = rd.score_run(self.info(), truth, readings)[0]["all"]
        c = got["candidate"]
        self.assertEqual((round(c["e50"], 6), c["in25"], c["low"], c["high"]), (round(math.log2(1.5), 6), 0.0, 0.0, 0.0))
        # wrote 500 and a copy of 400 fits 1500; nothing is over 0.95 x 1000 or under 0.6 x 1000.
        self.assertEqual((c["over"], c["under"]), (0.0, 0.0))
        self.assertEqual(got["hand"]["e50"], 0.0)
        self.assertEqual(round(got["main_capacity"]["e50"], 6), round(math.log2(0.9), 6))
        # A reading that says the copy fits where the write is past the truth.
        tight = {**truth, "wrote": {str(s): 700 for s in range(1, 61)}}
        c = rd.score_run(self.info(), tight, readings)[0]["all"]["candidate"]
        self.assertEqual(c["over"], 1.0)
        # One that says it doesn't where a copy plainly fits.
        loose = {**truth, "wrote": {str(s): 100 for s in range(1, 61)}, "checks": [[s, 1, 400.0, 3] for s in range(61)]}
        low = rd.score_run(self.info(), loose, self.readings(450.0))[0]["all"]["candidate"]
        self.assertEqual((low["under"], low["low"]), (1.0, 1.0))
        # A node with every link its copies' says neither.
        full = {**loose, "checks": [[s, 3, 400.0, 3] for s in range(61)]}
        c = rd.score_run(self.info(), full, self.readings(450.0))[0]["all"]["candidate"]
        self.assertEqual((c["over"], c["under"]), (0.0, 0.0))

    def test_the_three_seconds_after_a_step_are_left_out(self):
        truth = self.truth()
        # Truth halves at 30 s; the reading is right again from 33.
        truth["rows"] = [[t, 1000.0 if t <= 30_000 else 500.0, 900.0, 1100.0, 1, 1000.0 if t < 30_000 else 500.0]
                         for t, *_ in truth["rows"]]
        readings = [(t, 1000.0 if t < 33_000_000 else 500.0) for t, _ in self.readings(0)]
        got = rd.score_run(self.info("halve-7-10"), truth, readings)[0]["all"]["candidate"]
        self.assertEqual((got["n"], got["e50"], got["in25"]), (48, 0.0, 1.0))
        got = rd.score_run(self.info("star-7-10"), truth, readings)[0]["all"]["candidate"]
        self.assertEqual(got["n"], 51)

    def stepped(self, rates, avail):
        """(a run of these nominal rates, its truth of `avail(s)` a second)."""
        info = self.info()
        info.rates = rates
        truth = self.truth()
        truth["rows"] = [[t, float(avail(t // 1000)), 900.0, 1100.0, 1, float(avail(t // 1000))] for t, *_ in truth["rows"]]
        return info, truth

    def post(self, rates, avail):
        info, truth = self.stepped(rates, avail)
        return {way: [truth["rows"][i][0] // 1000 for i in ix] for way, ix in rd.post_steps(info, truth["rows"]).items()}

    def test_the_post_step_rows_are_from_the_step_to_where_the_truth_has_been_steady(self):
        halve = ((0, "20"), (30, "10"))
        # The sample at the step is of the second before it.
        self.assertEqual(self.post(halve, lambda s: 1000 if s <= 30 else 500), {"fall": list(range(31, 42))})
        self.assertEqual(self.post(((0, "10"), (30, "20")), lambda s: 500 if s <= 30 else 1000), {"rise": list(range(31, 42))})
        # It falls over 4 s: the 600 of 34 s is within a quarter of its level, steady then for 10 s at 44 s.
        slow = {31: 1000, 32: 900, 33: 700, 34: 600}
        self.assertEqual(self.post(halve, lambda s: 1000 if s <= 30 else slow.get(s, 500)), {"fall": list(range(31, 45))})
        # A quarter apart is steady, and more isn't: to the end.
        self.assertEqual(self.post(halve, lambda s: 500 if s % 2 else 625), {"fall": list(range(31, 42))})
        self.assertEqual(self.post(halve, lambda s: 500 if s % 2 else 630), {"fall": list(range(31, 61))})
        # To the next step, whichever way it goes.
        self.assertEqual(self.post(((0, "20"), (20, "10"), (25, "20")), lambda s: 1000 if s <= 20 or s > 25 else 500),
                         {"fall": list(range(21, 26)), "rise": list(range(26, 37))})
        self.assertEqual(self.post(((0, "20"), (12, "10"), (40, "5")), lambda s: 1000 if s <= 12 else 500 if s <= 40 else 250),
                         {"fall": [*range(13, 24), *range(41, 52)]})
        # None without a step, or of a rate that varies.
        self.assertEqual(self.post(((0, "20"),), lambda s: 1000), {})
        self.assertEqual(self.post(((0, "20"), (30, rd.VARYING)), lambda s: 1000), {})

    def test_the_post_step_scores_are_of_its_rows_the_three_seconds_among_them(self):
        info, truth = self.stepped(((0, "20"), (30, "10")), lambda s: 1000 if s <= 30 else 500)
        # A reading that takes 4 s to fall: 4 of the 11 rows read twice the truth.
        readings = [(t, 1000.0 if t < 35_000_000 else 500.0) for t, _ in self.readings(0)]
        parts = rd.score_run(info, truth, readings)[0]
        c = parts[("post-step", "fall")]
        self.assertEqual((c["candidate"]["n"], round(c["candidate"]["high"], 6), c["hand"]["high"]), (11, round(4 / 11, 6), 0.0))
        # The run's own leave out the 3 s.
        self.assertEqual((parts["all"]["candidate"]["n"], round(parts["all"]["candidate"]["high"], 6)), (48, round(2 / 48, 6)))
        self.assertEqual(rd.groups_of(info, ("post-step", "fall")), [("post-step", "fall")])
        # A step too near the end has too few rows to be told.
        info, truth = self.stepped(((0, "20"), (55, "10")), lambda s: 1000 if s <= 55 else 500)
        self.assertNotIn(("post-step", "fall"), rd.score_run(info, truth, readings)[0])

    def test_the_post_step_groups_are_the_halvings(self):
        """A part of fewer than MIN_ROWS rows enters no group, so a WAN's
        step, 5 s before the end, doesn't; and no uplink rises."""
        cells = REAL_CORPUS
        ways = {}
        for cell, (family, rates) in cells.items():
            for (_, old), (at, new) in zip(rates, rates[1:]):
                ways[cell] = ("fall" if float(new) < float(old) else "rise", rd.END_S - at)
        self.assertEqual(ways, {"halve-7-10": ("fall", 30), "halve-15-10": ("fall", 30), "halve-15-20": ("fall", 30), "wan-residential-seed-step": ("fall", 5)})
        self.assertGreater(rd.MIN_ROWS, 5)
        info = mock.Mock(rates=cells["wan-residential-seed-step"][1], family="wan")
        info.rate_at = lambda t: "20" if t < 55 else "10"
        truth = self.truth(avail=1000.0)
        ix = rd.post_steps(info, rd.rows_of(truth))["fall"]
        self.assertEqual([truth["rows"][i][0] // 1000 for i in ix], [56, 57, 58, 59, 60])
        parts = rd.score_run(info, truth, None)[0]
        self.assertNotIn(("post-step", "fall"), parts)
        self.assertIn("all", parts)

    def test_the_groups_of_a_run(self):
        info = self.info()
        self.assertEqual(rd.groups_of(info, "all"),
                         [("pooled", "all"), ("bucket", "off"), ("stack", "tcp"), ("stack,bucket", "tcp,off"), ("family", "star")])
        with mock.patch.object(rd, "STACKS", ("tcp", "chromium", "firefox", "str0m")):
            keys = [rd.sort_key("stack,bucket", x) for x in ("tcp,off", "tcp,profiles", "chromium,off", "firefox,profiles", "str0m,off")]
        self.assertEqual(keys, sorted(keys))

    def test_a_null_reading_counts_as_one_byte_a_second(self):
        got, nulls, n = rd.score_run(self.info(), self.truth(), self.readings(None))
        c = got["all"]["candidate"]
        self.assertEqual((nulls, n, c["in25"], c["low"]), (51, 51, 0.0, 1.0))
        self.assertEqual(round(c["e50"], 6), round(-math.log2(1000.0), 6))

    def test_only_samples_every_meter_has_are_scored(self):
        truth = self.truth(3)
        truth["rows"][1][3] = None  # no budget
        truth["rows"][2][1] = 0  # no truth
        got, _, n = rd.score_run(self.info(), truth, self.readings(1000.0))
        self.assertEqual((n, got["all"]["candidate"]["n"]), (1, 1))
        self.assertEqual(rd.rows_of({"rows": [[10_000, 1.0, None, 1.0, 1, 1.0], [11_000, 1.0, 1.0, 1.0, 1, None]]}), [])

    def test_a_part_by_links_or_rate_needs_ten_readings(self):
        truth = self.truth()
        for i, r in enumerate(truth["rows"]):
            r[4] = 2 if i < 9 else 12
        parts = rd.score_run(self.info("halve-7-10"), truth, self.readings(1000.0))[0]
        self.assertEqual(set(parts), {"all", ("links", "9+"), ("rate", "10"), ("rate", "5"), ("post-step", "fall")})
        self.assertEqual(parts[("rate", "10")]["candidate"]["n"], 20)
        self.assertEqual(parts[("rate", "5")]["candidate"]["n"], 28)

    def test_links_are_the_median_of_the_units_of_the_second(self):
        units = [(500_000, 1), (1_200_000, 3), (1_500_000, 5), (1_900_000, 9), (9_000_000, 2)]
        self.assertEqual(rd.links_at(units, 2_000_000), 5)
        self.assertEqual(rd.links_at(units, 500_000), 1)
        self.assertEqual(rd.links_at(units, 5_000_000), 0)
        self.assertEqual([rd.link_bin(n) for n in (0, 1, 2, 3, 4, 5, 8, 9)], ["0-1", "0-1", "2", "3-4", "3-4", "5-8", "5-8", "9+"])

    def test_the_summary_is_medians_over_runs_by_group(self):
        self.corpus()
        infos = self.infos("dev")
        truths = {n: json.loads((self.state / f"replay-truth/dev/{n}.json").read_text()) for n in infos}
        readings = {n: self.readings(TRUTH if i.family == "star" else 1.0) for n, i in infos.items()}
        got = rd.score(infos, truths, readings, True)
        kinds = {"pooled", "bucket", "stack", "stack,bucket", "links", "bucket,links", "family", "rate", "post-step"}
        self.assertEqual((got["runs"], set(got["groups"])), (4, kinds))
        self.assertEqual(list(got["groups"]), list(rd.KINDS_ORDER))
        self.assertEqual(list(got["groups"]["stack,bucket"]), ["tcp,off", "tcp,profiles"])
        self.assertEqual({k: d["hand"]["runs"] for k, d in got["groups"]["post-step"].items()}, {"fall": 2})
        c = got["groups"]["family"]["star"]["candidate"]
        # The star run's reading is its truth; the halving run's a byte a second.
        self.assertEqual((c["abs_e50"], c["in25"], c["runs"]), (0.0, 1.0, 2))
        self.assertGreater(got["groups"]["family"]["halve"]["candidate"]["abs_e50"], 0.9)
        self.assertEqual(got["headline"], got["groups"]["pooled"]["all"])
        self.assertEqual(set(got["headline"]), set(rd.METERS))
        self.assertEqual(sorted(got["groups"]["rate"]), ["10", "5"])
        self.assertTrue(got["worst"])
        self.assertEqual({infos[n].family for n in got["worst"]}, {"halve"})
        self.assertNotIn("worst", rd.score(infos, truths, readings, False))
        # A median is told to 3 places: whole, it is a run's, and its truth.
        for labels in got["groups"].values():
            for meters in labels.values():
                for d in meters.values():
                    for k in (*rd.COLS, "abs_e50"):
                        self.assertEqual(d[k], round(d[k], rd.PLACES))

    def test_the_floors_boundaries(self):
        results = []
        for n in range(3):
            info = rd.Run("dev", "star-7-10", "tcp", "off", 1)
            part = lambda x: {"hand": {"n": 10, "e10": x, "e50": x, "e90": x, "in25": x, "low": x, "high": x, "over": x, "under": x,
                                       "abs_e50": abs(x)}}
            results.append((info, {"all": part([0.0, 0.0, 3.0][n]), ("links", "9+"): part(1.0)}))
        with mock.patch.object(rd, "MIN_RUNS", 3):
            told = rd.merge(results)
        self.assertEqual(set(told), {"pooled", "bucket", "stack", "stack,bucket", "links", "bucket,links", "family"})
        # The median of the runs, not their mean.
        self.assertEqual(told["pooled"]["all"]["hand"]["e50"], 0.0)
        with mock.patch.object(rd, "MIN_RUNS", 4):
            self.assertEqual(rd.merge(results), {})
        self.assertEqual(REAL_MIN_RUNS, 32)

    def test_a_part_of_exactly_ten_readings_is_told(self):
        for n, told in ((9, False), (10, True)):
            truth = self.truth()
            for i, r in enumerate(truth["rows"]):
                r[4] = 12 if i < n else 1
            parts = rd.score_run(self.info(), truth, self.readings(1000.0))[0]
            self.assertEqual(("links", "9+") in parts, told, n)

    def test_the_places(self):
        self.assertEqual([rd.rounded(x) for x in (0.12345, -0.0004, 2.0, None)], [0.123, 0.0, 2.0, None])
        self.assertEqual(rd.PLACES, 3)

    def test_the_quantiles_are_their_own(self):
        truth = self.truth()
        # log2 errors -0.5, 0, 1 in the order of time; a tenth of them at most the first.
        readings = []
        for t in range(301):
            s = t / 5
            readings.append((t * 200_000, 1000.0 * 2 ** (-0.5 if s < 12 else 1.0 if s > 56 else 0.0)))
        c = rd.score_run(self.info(), truth, readings)[0]["all"]["candidate"]
        self.assertEqual([round(c[k], 6) for k in ("e10", "e50", "e90")], [0.0, 0.0, 0.0])
        readings = [(t * 200_000, 1000.0 * 2 ** (-0.5 if t / 5 < 20 else 1.0 if t / 5 > 45 else 0.0)) for t in range(301)]
        c = rd.score_run(self.info(), truth, readings)[0]["all"]["candidate"]
        self.assertEqual([round(c[k], 6) for k in ("e10", "e50", "e90")], [-0.5, 0.0, 1.0])

    def test_readings_are_keyed_by_whole_milliseconds(self):
        # 16.4 s in seconds times 1e6 is under 16400000.
        self.assertLess(16_400 / 1000 * 1e6, 16_400_000)
        truth = {**self.truth(1), "rows": [[16_400, 1000.0, 1.0, 1.0, 1, 1000.0]]}
        got = rd.score_run(self.info(), truth, [(16_200_000, 8000.0), (16_400_000, 1000.0), (60_000_000, 1.0)])[0]["all"]
        self.assertEqual(got["candidate"]["e50"], 0.0)
        self.assertEqual(rd.score_run(self.info("halve-7-10"), truth, None)[0]["all"]["hand"]["n"], 1)

    def test_the_summarys_rows_count_the_samples_scored_not_the_nulls(self):
        self.corpus()
        infos = self.infos("dev")
        truths = {n: json.loads((self.state / f"replay-truth/dev/{n}.json").read_text()) for n in infos}
        rows = sum(len(rd.rows_of(t)) for t in truths.values())
        readings = {n: [(t, None if 10_000_000 <= t < 10_600_000 else c) for t, c in self.readings(1000.0)] for n in infos}
        got = rd.score(infos, truths, readings, True)
        self.assertGreater(rows, 0)
        self.assertEqual(got["rows"], rows)
        self.assertEqual(got["null_readings"], len(infos))
        self.assertEqual(sum(d["rows"] for d in [got["groups"]["pooled"]["all"]["candidate"]]), rows - 3 * sum(
            i.family == "halve" for i in infos.values()))

    def test_a_group_of_fewer_runs_is_left_out(self):
        self.corpus()
        infos = self.infos("dev")
        truths = {n: json.loads((self.state / f"replay-truth/dev/{n}.json").read_text()) for n in infos}
        readings = {n: self.readings(1000.0) for n in infos}
        with mock.patch.object(rd, "MIN_RUNS", 3):
            got = rd.score(infos, truths, readings, True)["groups"]
        self.assertIn("pooled", got)
        self.assertNotIn("bucket", got)
        self.assertNotIn("family", got)
        for labels in got.values():
            for meters in labels.values():
                self.assertGreaterEqual(meters["hand"]["runs"], 3)

    def test_the_worst_runs_are_ids_the_worst_first(self):
        info = rd.Run("dev", "star-7-10", "tcp", "off", 1)
        results = []
        for i in range(rd.WORST + 3):
            part = {"all": {"candidate": {"abs_e50": 1 + 0.104 * i}, "hand": {"abs_e50": 1.0}}}
            this = rd.Run("dev", "star-7-10", "tcp", "off", 1)
            this.id = f"r{i:02d}"
            results.append((this, part))
        results.append((info, {"all": {"candidate": {"abs_e50": 0.2}, "hand": {"abs_e50": 1.0}}}))
        got = rd.worst(results)
        self.assertEqual(rd.WORST, 10)
        self.assertEqual(got, [f"r{i:02d}" for i in range(rd.WORST + 2, 2, -1)])

    def test_the_readings_must_reach_the_end_in_order(self):
        line = lambda t: json.dumps({"ev": "m", "t": t, "meter": "looped:w", "cap": 1.0})
        self.assertEqual(rd.read_readings("\n".join(line(t) for t in (0, 60_000_000)), "x"), [(0, 1.0), (60_000_000, 1.0)])
        other = lambda **k: json.dumps({"ev": "m", "t": 60_000_000, "meter": "uplink", "cap": 1.0, **k})
        for bad in ("", line(0), line(0) + "\n" + line(0) + "\n" + line(60_000_000), other(cap="1"), other(cap=True), other(cap=math.nan),
                    other(cap=math.inf), other(cap=10**400), other(cap=-(10**400)), other(t=6e7), other(t="60000000")):
            with self.assertRaises(Failed):
                rd.read_readings(bad, "x")
        self.assertEqual(rd.read_readings(other(cap=10**308), "x"), [(60_000_000, 10**308)])

    def test_the_hand_check(self):
        summary = {"groups": {"pooled": {"all": {"hand": {"abs_e50": 0.51}}},
                              "bucket": {"off": {"hand": {"abs_e50": 0.33}}, "profiles": {"hand": {"abs_e50": 0.7}}}}}
        with mock.patch.object(rd, "KNOWN", {"pooled": 0.5, "off": 0.33, "profiles": 0.65}), mock.patch.object(rd, "BUCKETS", ("off", "profiles")):
            lines, ok = rd.hand_check(summary)
        self.assertFalse(ok)
        self.assertEqual(len(lines), 3)
        self.assertIn("PAST", lines[2])


class Leaks(Case):
    """Nothing a weights' writer can read names a run, its seed, its nominal
    rate or its family, or tells a run's error."""

    def setUp(self):
        super().setUp()
        self.corpus()
        self.weights.write_text('{"cap": 900000, "ramp": 0.01}\n')
        _, out, _ = self.run_dev()
        self.out = self.state / "replay/dev-01"
        (self.out / "stdout.txt").write_text(out)
        infos = self.infos("dev")
        errors = []
        for run, i in infos.items():
            truth = json.loads((self.state / f"replay-truth/dev/{run}.json").read_text())
            readings = rd.read_readings((self.work / f"runs/dev-01/readings/{run}.jsonl").read_text(), run)
            parts = rd.score_run(i, truth, readings)[0]["all"]
            errors += [v for d in parts.values() for k, v in d.items() if k != "n"]
        self.errors = [e for e in errors if e != round(e, rd.PLACES)]
        self.assertTrue(self.errors)
        # What a builder can read, as one tree: the corpus's files, the run's
        # readings, and the harness's small files of the use and the ledger.
        self.tree = self.tmp / "tree"
        shutil.copytree(self.work, self.tree / "work")
        shutil.copytree(self.out, self.tree / "use")
        shutil.copy(self.state / "replay-ledger.jsonl", self.tree / "use/replay-ledger.jsonl")

    def found(self):
        return leaks(self.tree, set(self.infos("dev")) | set(self.infos("validation")), self.errors, len(self.infos("dev")))

    def test_the_tree_says_nothing_of_its_runs(self):
        self.assertEqual(self.found(), [])
        self.assertEqual(sorted(p.name for p in (self.tree / "work/runs/dev-01/readings").iterdir()),
                         sorted(f"{r}.jsonl" for r in self.infos("dev")))

    def test_a_planted_leak_is_found(self):
        run = self.rid("star-7-10-tcp-off-s1")
        study = self.tree / "work/study" / run
        summary = json.loads((self.tree / "use/summary.json").read_text())
        facts = json.loads((study / "facts.json").read_text())

        def write(path, text):
            return lambda: path.write_text(text)

        def edit(path, **more):
            return lambda: path.write_text(json.dumps({**json.loads(path.read_text()), **more}))

        def unlocked(path, text):
            def act():
                path.chmod(0o644)
                path.write_text(text)
            return act

        tokens = study / "tokens.jsonl"
        token = json.loads(tokens.read_text().splitlines()[0])
        obs = study / "obs.jsonl"
        plants = {
            "a directory's name": lambda: (self.tree / "work/study/star-7-10-tcp-off-s1").mkdir(),
            "a file's name": lambda: (self.tree / "work/runs/dev-01/readings/star-7-10-tcp-off-s1.jsonl").write_text(
                json.dumps({"ev": "m", "t": 0, "meter": "looped:w", "cap": 1}) + "\n"),
            "the cell in a fact": unlocked(study / "facts.json", json.dumps({**facts, "cell": "halve-7-10"})),
            "the cell in an obs fact": unlocked(self.tree / f"work/obs/validation/{self.rid('star-7-10-tcp-off-s5')}.json",
                                                json.dumps({**facts, "cell": "halve-7-10"})),
            "the family in a fact": unlocked(study / "facts.json", json.dumps({**facts, "family": "halve"})),
            "the seed in a fact": unlocked(study / "facts.json", json.dumps({**facts, "seed": 1})),
            "the rate in a fact": unlocked(study / "facts.json", json.dumps({**facts, "rates": [[0, "10"]]})),
            "a name in the lines": unlocked(obs, '{"ev":"x","run":"wan-super-peer"}\n' + obs.read_text()),
            "a seed in the lines": unlocked(obs, '{"ev":"x","run":"a-s3"}\n' + obs.read_text()),
            "the truth in a token line": write(tokens, json.dumps({**token, "truth": 5}) + "\n"),
            "the cell in the bytes": write(study / "tokens.bin", b"\0star-15-20\0".decode()),
            "the rate in the schema": write(study / "schema.json", '{"x": "10 Mbit"}'),
            "a schema that differs": write(study / "schema.json", '{"x": "b"}'),
            "the seed in the study's header": unlocked(self.tree / "work/study/study.json", '{"seed": 3}'),
            "a name in the reading's": write(self.tree / f"work/runs/dev-01/readings/{run}.jsonl",
                                                json.dumps({"ev": "m", "t": 0, "meter": "looped:w", "cap": 1, "truth": 4}) + "\n"),
            "the worst runs with their differences": edit(self.tree / "use/summary.json", worst=[[run, 0.41]]),
            "a map of runs to errors": edit(self.tree / "use/summary.json", per_run={run: 0.41}),
            "a nested map of runs to errors": edit(self.tree / "use/summary.json", per_run={run: {"e50": 0.41}}),
            "a list of errors": edit(self.tree / "use/summary.json", errors=[0.1] * 40),
            "a run's whole score": edit(self.tree / "use/summary.json", hand=self.errors[0]),
            "a cell in the summary": edit(self.tree / "use/summary.json", note="star-3-20"),
            "a run's error in the tables": lambda: (self.tree / "use/tables.txt").write_text(f"{run}  +0.41\n"),
            "a run's error in the output": lambda: (self.tree / "use/stdout.txt").write_text(f"worst {run} +0.41\n"),
            "a seed in the ledger": lambda: (self.tree / "use/replay-ledger.jsonl").write_text('{"note": "cell-s4"}\n'),
        }
        for what, plant in plants.items():
            kept = self.tree.with_name("kept")
            shutil.copytree(self.tree, kept, dirs_exist_ok=True)
            plant()
            self.assertTrue(self.found(), f"a leak went unseen: {what}")
            shutil.rmtree(self.tree)
            shutil.move(kept, self.tree)
        self.assertEqual(self.found(), [])


class Output(Case):
    def test_a_run_prints_its_tables_and_a_json_summary_of_the_same(self):
        self.corpus()
        _, out, _ = self.run_dev()
        self.assertIn("bucket=off", out)
        self.assertIn("main_capacity", out)
        self.assertIn("rate=10", out)
        self.assertIn("null readings", out)
        self.assertIn("worst against the hand net", out)
        summary = json.loads((self.state / "replay/dev-01/summary.json").read_text())
        self.assertEqual(set(summary), {"split", "runs", "rows", "headline", "groups", "null_readings", "worst", "id", "kind", "sha256",
                                        "note", "cut", "reference", "walls"})
        self.assertEqual(summary["cut"], "lowered")
        d = summary["groups"]["pooled"]["all"]["candidate"]
        self.assertEqual(set(d), {"runs", "rows", *rd.COLS, "abs_e50"})
        self.assertTrue((self.state / "replay/dev-01/tables.txt").read_text().startswith("group"))

    def test_the_tables_columns_line_up(self):
        self.corpus()
        self.run_dev()
        lines = (self.state / "replay/dev-01/tables.txt").read_text().splitlines()
        self.assertEqual({len(x) for x in lines}, {len(lines[0])})
        self.assertIn("bucket,links=off 2", "\n".join(lines))
        self.assertIn("stack,bucket=tcp,profiles", "\n".join(lines))
        self.assertIn("post-step=fall", "\n".join(lines))
        self.assertLess(max(len(f"stack,bucket={x},{b}") for x in ("tcp", "chromium", "firefox", "str0m") for b in rd.BUCKETS), lines[0].index("meter"))

    def test_a_run_prints_no_truth_but_errors(self):
        self.corpus()
        _, out, _ = self.run_dev()
        text = out + (self.state / "replay/dev-01/summary.json").read_text()
        self.assertNotIn(str(TRUTH), text)
        self.assertNotIn(str(TRUTH // 2), text)
        for run in json.loads((self.state / "replay/dev-01/summary.json").read_text())["worst"]:
            self.assertIn(run, self.infos("dev"))

    def test_validate_prints_aggregates_alone(self):
        self.corpus()
        code, out, _ = self.cli("validate", "--weights", str(self.weights))
        self.assertEqual(code, 0)
        self.assertIn("bucket=off", out)
        self.assertNotIn("worst against", out)
        for run, i in self.infos("validation").items():
            self.assertNotIn(i.name, out)
            self.assertNotIn(run, out)
        summary = json.loads((self.state / "replay/validate-01/summary.json").read_text())
        self.assertEqual((summary["split"], summary["runs"], "worst" in summary), ("validation", 4, False))
        self.assertFalse((self.work / "runs/validate-01").exists())
        (entry,) = self.ledger()
        self.assertEqual((entry["kind"], entry["status"]), ("validate", "done"))

    def test_validation_truth_is_read_by_validate_alone(self):
        self.corpus()
        seen = []
        real = rd.Truth.bytes

        def read(this, name):
            seen.append(this.split)
            return real(this, name)

        with mock.patch.object(rd.Truth, "bytes", read):
            self.run_dev()
            self.assertEqual(set(seen), {"dev"})
            self.cli("ledger")
            seen.clear()
            self.cli("validate", "--weights", str(self.weights))
            self.assertEqual(set(seen), {"validation"})

    def test_the_candidate_of_the_hand_net_reads_as_it(self):
        self.corpus()
        self.weights.write_text(HAND_NET)
        _, _, _ = self.run_dev()
        summary = json.loads((self.state / "replay/dev-01/summary.json").read_text())
        for labels in summary["groups"].values():
            for meters in labels.values():
                self.assertEqual(meters["candidate"], meters["hand"])
        self.assertEqual(summary["worst"], [])


if __name__ == "__main__":
    unittest.main()
