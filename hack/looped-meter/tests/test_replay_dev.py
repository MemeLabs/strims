# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""replay_dev.py over a fake replay binary and a lake of a few fabricated
runs: the two budgets and their charge, the weights check, the corpus and
what no file of it holds, the truth's reader, the scores against score.py's
definitions, and that no command line reaches a reserved cell or seed.

  python3 hack/looped-meter/tests/test_replay_dev.py
"""

import contextlib
import io
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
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

# meter_bench's replay: a reading every 200 ms to the last ctx line, the cap
# the weights name (and their ramp times the reading's time), null where they
# say; a {"bad": why} refused. It logs its
# calls (with the STRIMS_ variables it saw) beside itself, and at --dump-tokens
# writes tokens whose truths are --truth's.
FAKE = '''#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
flag = lambda n: a[a.index(n) + 1] if n in a else None
if a[0] != "replay":
    sys.exit("only replay")
obs, dump, truth = flag("--obs"), flag("--dump-tokens"), flag("--truth")
weights = flag("--meters").split("looped:")[-1]
with open(__file__ + ".log", "a") as f:
    f.write(json.dumps({"args": a, "strims": [k for k in os.environ if k.startswith("STRIMS_")]}) + "\\n")
net = {}
if weights != "main":
    try:
        net = json.load(open(weights))
    except ValueError as e:
        sys.exit(f"Error: {weights}: {e}")
    if "bad" in net:
        sys.exit(f"Error: {weights}: {net['bad']}")
    if "die" in net:
        os.kill(os.getpid(), 9)
    if net.get("crash") and "check-" not in obs:
        sys.exit("Error: it crashed")
    cap = net.get("cap", 1.0)
out = []
for line in open(obs):
    o = json.loads(line)
    if o["o"] == "ctx" and o["t"] % 200000 == 0:
        c = cap + net.get("ramp", 0) * o["t"] if weights != "main" else 1.0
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
    run["env"]["STRIMS_SIM_RTC"] = "off"
    halve = name.startswith("halve")
    meter = [[400, None, 1_250_000, None, None, 1, 0, 0]]
    for s in range(1, 70):
        avail = TRUTH // (2 if halve and s > 30 else 1)
        meter.append([s * 1000, 500_000, avail, None if s == 12 else 700_000, 5, 2, 1, 9])
    run["meter"] = meter
    # The budget's lowering (cut="lowered") without a cut of the copy window.
    run["windows"] = [[*w[:4], 0, w[5]] for w in run["windows"]]
    # A push of a unit a second, to one viewer or both.
    n = len(run["sends"])
    for s in range(2, 61):
        for peer in ((1, 2) if s % 2 else (1,)):
            run["sends"].append(fx.send(n, 64 * s, s * 1000, peer=peer))
            n += 1
    return run


# Every cell the harness or its reserve names, and what a name or its facts
# are made of.
REAL_CELLS = (*rd.CELLS, *rd.RESERVED_CELLS)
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
        for k, v in {**PATCH, "HAND": hand}.items():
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
        return rd.Harness(state=self.state, work=self.work, bench=bench, out=out or io.StringIO(), workers=0)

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
        log = Path(str(self.fake) + ".log")
        return [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []

    def ledger(self):
        return rd.Ledger(self.state / "replay-ledger.jsonl").entries()

    def fill(self, n):
        """A ledger of n DEV runs that were killed outright."""
        self.state.mkdir(parents=True, exist_ok=True)
        with open(self.state / "replay-ledger.jsonl", "a") as f:
            for i in range(1, n + 1):
                f.write(json.dumps({"n": i, "id": f"dev-{i:02d}", "kind": "dev", "status": "started", "time": "t", "note": ""}) + "\n")

    def run_dev(self):
        return self.cli("run", str(self.weights), "--note", "a change")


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
        self.assertEqual(list(wrote), [1])
        self.assertEqual(sum(wrote.values()), sum(w[2] for w in run["writes"]))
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
        self.assertEqual(rd.truth_of_run(run, hand, {}, [])["rows"], [[10_100, 2, 1, 3, 1, 10_000_000.0]])

    def test_sends_without_a_message_are_counted(self):
        with mock.patch.object(sim_obs, "tally", lambda run: {"unplaced": 3}):
            out = self.corpus()
        self.assertIn("sends without a message: 24;", out)
        self.assertEqual(self.harness().manifest()["unplaced"], 24)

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
        code, _, err = self.cli("run", str(self.weights), "--note", "x")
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
            code, out, _ = self.cli("validate", str(self.weights))
            self.assertEqual(code, 0)
            self.assertIn(f"validate-0{k} charged", out)
        n = len(self.calls())
        code, _, err = self.cli("validate", str(self.weights))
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
        self.assertEqual(self.cli("validate", str(self.weights))[0], 1)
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
        code, _, err = self.cli("validate", str(self.weights))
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
        h = self.harness()
        made = h.bench.sha256()
        shas = iter([made, "b"])
        h.bench.sha256 = lambda: next(shas, "b")
        with self.assertRaisesRegex(Failed, "rebuilt during the run; dev-01 is spent"):
            h.use("dev", self.weights, "x")
        self.assertEqual([e["status"] for e in self.ledger()], ["failed"])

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
        code, _, err = self.cli("validate", str(self.weights))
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
            entry = h.use("dev", self.weights, "x")
            self.assertEqual(entry["status"], "done", at)
            self.assertIsNone(h.out)
            self.assertEqual(self.ledger()[-1]["status"], "done", at)
            self.assertNotIn("reason", self.ledger()[-1])
        # Before a charge it stops the call and spends nothing.
        n = len(self.ledger())
        with mock.patch.object(rd.os, "dup2"), mock.patch.object(rd.sys, "stdout", mock.Mock(fileno=lambda: 1)):
            code = rd.main(["run", str(self.weights), "--note", "x"], harness=self.harness(Gone("budget")))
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

    def test_a_changed_bench_is_refused(self):
        self.corpus()
        self.fake.write_text(FAKE + "# another\n")
        n = len(self.calls())
        for argv in (("run", str(self.weights), "--note", "x"), ("validate", str(self.weights))):
            code, _, err = self.cli(*argv)
            self.assertEqual(code, 1)
            self.assertIn("the columns would be two benches'; nothing is spent", err)
        self.assertEqual((self.ledger(), len(self.calls())), ([], n))
        self.assertFalse((self.state / "replay").exists())
        self.assertIn("`run` and `validate` refuse it", self.cli("corpus")[1])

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
        code, _, err = self.cli("run", str(self.weights), "--note", " ")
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
        import time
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
        self.assertEqual(set(parts), {"all", ("links", "9+"), ("rate", "10"), ("rate", "5")})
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
        self.assertEqual((got["runs"], set(got["groups"])), (4, {"pooled", "bucket", "stack", "links", "bucket,links", "family", "rate"}))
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
        self.assertEqual(set(told), {"pooled", "bucket", "stack", "links", "bucket,links", "family"})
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
        for bad in ("", line(0), line(0) + "\n" + line(0) + "\n" + line(60_000_000)):
            with self.assertRaises(Failed):
                rd.read_readings(bad, "x")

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
        code, out, _ = self.cli("validate", str(self.weights))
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
            self.cli("validate", str(self.weights))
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
