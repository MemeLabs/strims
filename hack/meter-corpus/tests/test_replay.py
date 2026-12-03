#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The scorer over a made-up corpus and made-up benches in the real sandbox,
planted leaks among them:

    python3 hack/meter-corpus/tests/test_replay.py
"""

import contextlib
import hashlib
import io
import json
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import corpus_spec  # noqa: E402
import replay  # noqa: E402
import scorer  # noqa: E402
import supplement_spec  # noqa: E402
from dev_run import Failed  # noqa: E402

# In truth files and nowhere a candidate or a reader of the scorer's output
# may see it: every DEV and VALIDATION truth, and CEILING's own.
TRUTH = 887766
CEILING_TRUTH = 554433
TEST_TRUTH = 331122
T0 = 5_000_000_000
# A node's file: JSON lines of ["T", ms] and ["I", ms, main].
BENCH = r"""#!/usr/bin/env python3
import json, os, sys
HIDDEN = __HIDDEN__
blind = sys.argv[2] == "--blind"
name = sys.argv[3 if blind else 2]
records, at = [], 0
for line in sys.stdin.read().split("\n")[:-1]:
    records.append(json.loads(line) + ([at] if line.startswith('["T"') else []))
    at += len(line) + 1
out = lambda x: print(x, flush=True)
if name == "--reference":
    for r in records:
        if r[0] == "I":
            out(f"I {r[1] * 1000000 + __T0__} {r[2]}")
        else:
            role = r[2].removeprefix("held-")
            out(f"T {r[1] * 1000000 + __T0__} 1 {int(role == 'seed')} {int(role == 'relay')} null {r[4]}")
    sys.exit()
main, ticks = "null", [r for r in records if r[0] == "T"]
if name == "snoop":
    seen = [p for p in HIDDEN if os.path.exists(p)]
    if seen or os.path.exists("/proc/self"):
        sys.exit("saw " + " ".join(seen))
if name == "crash":
    sys.exit("down")
if name == "hog":
    held = bytearray(2 << 30)
if name == "fill":
    for k in range(32):
        open(f"/out/{k}", "wb").write(bytes(8 << 20))
# Down on a node of VALIDATION's or TEST's alone, quoting it.
if name == "leak" and any(r[0] == "T" and r[2].startswith("held-") for r in records):
    sys.exit("quoted " + records[0][0] + records[-1][2])
n = 0
for r in records:
    if r[0] == "I":
        main = r[2]
        continue
    n += 1
    if name == "main":
        out(main)
    elif name in ("good", "snoop", "leak", "hog", "fill"):
        # Blind, it reads half.
        out(r[3] // 2 if blind else r[3])
    elif name == "lookahead":
        out(len(ticks))
    elif name == "random":
        out(int.from_bytes(os.urandom(4), "big"))
    elif name == "extra":
        out(1)
        if n == 1:
            out(1)
    elif name == "words":
        out("sneaky words")
    elif name == "unlike-main":
        out(1)
"""


class Benches:
    """Candidates() that builds nothing: every commit is the fake bench."""

    def __init__(self, path):
        self.path = path

    def build(self, rev, limit):
        if rev == "missing":
            raise Failed("missing names no commit here")
        return rev * 8, str(self.path), hashlib.sha256(self.path.read_bytes()).hexdigest()


class Corpus:
    """A made-up corpus of `n` DEV and VALIDATION runs of a seed and a relay,
    under `root`."""

    def __init__(self, root, n=34):
        self.private, self.inputs = root / "private", root / "inputs"
        self.private.mkdir(mode=0o700)
        (self.private / "salt").write_bytes(b"s" * 32)
        runs = {}
        for split, count, truth in (("dev", n, TRUTH), ("validation", n, TRUTH), ("test", 2, TEST_TRUTH),
                                    ("ceiling", 2, CEILING_TRUTH)):
            manifest = {}
            for k in range(count):
                rid = f"r{split[0]}{k:015d}"
                runs[rid] = {"split": split, "name": f"{split}/f/{k}/push-read", "family": "f", "stack": "tcp",
                             "bucket": "off", "seed": 1, "exp": "push-read", "env": {"UP_SCALE": "seed@30:0.5"},
                             "held_up": False, "held_kbit": False, "variant": "v"}
                manifest[rid] = self.run(split, rid, truth)
            (self.private / f"manifest-{split}.json").write_text(json.dumps(manifest))
            (self.private / f"link-{split}.json").write_text("{}")
        (self.private / "map.json").write_text(json.dumps({"runs": runs, "nodes": {}}))

    def run(self, split, rid, truth):
        d = self.inputs / ("study" if split == "dev" else f"replay/{split}") / rid
        d.mkdir(parents=True)
        nodes, files = {}, {}
        for host, role in enumerate(("seed", "relay")):
            nid = f"n{rid[1]}{host}{rid[-14:]}"
            lines = []
            for ms in range(0, 60_100, 100):
                if ms % 1000 == 0:
                    lines.append(json.dumps(["I", ms, truth // 4]))
                held = "held-" if split in ("validation", "test") else ""
                lines.append(json.dumps(["T", ms, held + role, truth]))
            path = d / f"{nid}.ppcap.zst"
            subprocess.run(["zstd", "-q", "-o", path], input=("\n".join(lines) + "\n").encode(), check=True)
            files[nid] = hashlib.sha256(path.read_bytes()).hexdigest()
            nodes[nid] = {"host": host, "incarnation": 0, "role": role, "crashed": False, "t0_ns": T0,
                          "first_ms": 0.0, "last_ms": 60_000.0, "competing": [],
                          "rows": [[t, truth, 1, None, truth, 1] for t in range(0, 61_000, 1000)]}
        data = json.dumps({"competing": [], "nodes": nodes}).encode()
        t = self.private / "truth" / split / f"{rid}.json"
        t.parent.mkdir(parents=True, exist_ok=True)
        t.write_bytes(data)
        return {"files": files, "truth": hashlib.sha256(data).hexdigest()}


class Replays(unittest.TestCase):
    # The supplement's splits `made`'s scorer waits for.
    supplement_splits = ()

    @classmethod
    def setUpClass(cls):
        cls.root = Path(tempfile.mkdtemp(prefix="meter-scorer-test-"))
        cls.corpus = Corpus(cls.root)
        hidden = [str(cls.corpus.private), str(cls.corpus.inputs), str(HERE.parent.parent), str(Path.home())]
        cls.bench = cls.root / "bench.py"
        cls.bench.write_text(BENCH.replace("__HIDDEN__", repr(hidden)).replace("__T0__", str(T0)))
        cls.bench.chmod(0o755)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.root)

    def setUp(self):
        self.work = self.root / "work"
        shutil.rmtree(self.work, ignore_errors=True)
        shutil.rmtree(self.corpus.private / "score", ignore_errors=True)
        shutil.rmtree(self.root / "ceiling", ignore_errors=True)
        self.out = io.StringIO()
        self.scorer = self.made()
        ref = self.corpus.private / "score" / "reference"
        ref.mkdir(parents=True)
        shutil.copy2(self.bench, ref / "meter_bench")
        (ref / "reference.json").write_text(json.dumps(
            {"commit": "c" * 40, "sha256": hashlib.sha256(self.bench.read_bytes()).hexdigest()}))

    def made(self):
        made = scorer.Scorer(self.corpus.private, self.corpus.inputs, self.work, candidates=Benches(self.bench),
                             out=self.out)
        # The corpus alone, a test of the supplement's aside.
        made.supplement_splits = self.supplement_splits
        return made

    def call(self, *argv):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = replay.main(list(argv), made=self.made())
        self.out.write(err.getvalue())
        return code

    def entries(self):
        return self.scorer.ledger.entries()

    def gate(self, *groups):
        path = self.root / "gate.json"
        path.write_text(json.dumps({"gated": groups or [["seed", "filled"], ["relay", "filled"]]}))
        self.assertEqual(self.call("freeze-gate", str(path)), 0, self.out.getvalue())

    def assert_no_truth(self):
        """Nothing told or kept holds a truth value: they're whole numbers
        the tables, of log ratios and shares, don't reach."""
        text = self.out.getvalue()
        kept = [p for d in (self.corpus.private / "score", self.work) if d.exists() for p in d.rglob("*")
                if p.is_file() and "reference" not in p.parts and p.parent.name not in ("ref", "cand")]
        for p in kept:
            text += p.read_text(errors="replace")
        for value in (TRUTH, TEST_TRUTH, CEILING_TRUTH):
            self.assertNotIn(str(value), text)

    def test_a_run_charges_scores_and_judges(self):
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "first"), 0, self.out.getvalue())
        out = self.out.getvalue()
        self.assertIn("dev-01 charged (19 dev uses left after it)", out)
        self.assertIn("PASS", out)
        self.assertIn("seed filled", out)
        self.assertIn("none is worse", out)
        self.assert_no_truth()
        entry, = self.entries()
        self.assertEqual((entry["status"], entry["headline"]["meters"]["candidate"]["abs_err"],
                          entry["headline"]["meters"]["main"]["abs_err"]), ("done", 0.0, 2.0))
        self.assertEqual(sorted(entry["pins"]["manifests"]), ["ceiling", "dev", "test", "validation"])
        # Blind, the candidate reads half and main the same: apart.
        self.assertIn("blind=relay filled", out)
        blind = json.loads((self.corpus.private / "score/uses/dev-01/summary.json").read_text())["groups"]["blind"]
        self.assertEqual((blind["relay filled"]["meters"]["candidate"]["abs_err"],
                          blind["relay filled"]["paired"]["abs_err"]), (1.0, -1.0))
        # The references' readings are gone, DEV's of the candidate stay.
        self.assertEqual(sorted(p.name for p in (self.work / "runs" / "dev-01").iterdir()), ["cand", "cand-blind"])
        # The seed's uplink steps at 30 s: 3 s of its rows are left out.
        summary = json.loads((self.corpus.private / "score/uses/dev-01/summary.json").read_text())
        roles = summary["groups"]["role"]
        self.assertEqual(roles["relay filled"]["rows"], 34 * 51)
        self.assertEqual(roles["seed filled"]["rows"], 34 * 48)

    def test_a_use_writes_the_designers_view(self):
        self.gate()
        mapped = self.corpus.private / "map.json"
        self.addCleanup(mapped.write_bytes, mapped.read_bytes())
        runs = json.loads(mapped.read_text())
        for run in runs["runs"].values():
            run.update(family="secret-family", stack="secret-stack", bucket="secret-bucket")
        mapped.write_text(json.dumps(runs))
        for argv in (("run", "good", "--commit", "a", "--note", "secret-note"), ("validate", "good", "--commit", "a")):
            self.assertEqual(self.call(*argv), 0, self.out.getvalue())
        uses = self.corpus.private / "score" / "uses"
        view = (uses / "dev-01" / "designer.txt").read_text()
        self.assertIn(f"for the designer, this file alone: {uses / 'dev-01' / 'designer.txt'}", self.out.getvalue())
        self.assertTrue(view.startswith(f"dev-01: good at {'a' * 8}\n"), view)
        for said in ("seed filled", "blind=relay filled", "read nothing at 0 of", "PASS", "none is worse"):
            self.assertIn(said, view)
        # The full report has what the view leaves out.
        full = (uses / "dev-01" / "tables.txt").read_text()
        for secret in ("secret-family", "secret-stack", "secret-bucket", "uplink"):
            self.assertIn(secret, full)
        for secret in ("secret", "uplink", "stack", "bucket", "family", "c" * 40, str(TRUTH)):
            self.assertNotIn(secret, view)
        self.assertEqual([x for x in view.splitlines() if x.split()[:1] == ["main"]], [])
        held = (uses / "validation-01" / "designer.txt").read_text()
        self.assertIn("PASS", held)
        self.assertNotIn("worst", held)
        self.assertNotIn("secret", held)

    def test_a_gate_judges_and_stays(self):
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
        self.assertIn("PASS", self.out.getvalue())
        self.assertEqual(self.call("freeze-gate", str(self.root / "gate.json")), 1)
        gate = self.corpus.private / "score" / "gate.json"
        gate.chmod(0o600)
        gate.write_text(json.dumps({"gated": [["seed", "filled"]]}))
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("the gate isn't the one", self.out.getvalue())

    def test_dry_charges_and_scores_nothing_and_is_logged(self):
        for cmd in ("run", "validate", "test"):
            self.assertEqual(self.call(cmd, "good", "--commit", "a", "--dry"), 0, self.out.getvalue())
        self.assertEqual(self.entries(), [])
        self.assertFalse((self.corpus.private / "score" / "uses").exists())
        self.assertNotIn("|err|", self.out.getvalue())
        self.assertNotIn("verdict", self.out.getvalue())
        # A held split's readings go, and the references' of DEV's.
        self.assertEqual(sorted(p.name for p in (self.work / "runs").iterdir()), ["dry-dev"])
        self.assertEqual(sorted(p.name for p in (self.work / "runs" / "dry-dev").iterdir()), ["cand", "cand-blind"])
        self.assertEqual([(e["cmd"], e["kind"], e["candidate"]) for e in self.logged()],
                         [("dry", k, "good") for k in ("dev", "validation", "test")])

    def test_validate_and_test_need_the_gate_and_keep_no_readings(self):
        self.assertEqual(self.call("validate", "good", "--commit", "a"), 1)
        self.assertEqual(self.entries(), [])
        self.gate()
        for _ in range(2):
            self.assertEqual(self.call("validate", "good", "--commit", "a"), 0, self.out.getvalue())
        self.assertEqual(self.call("validate", "good", "--commit", "a"), 1)
        self.assertIn("that budget is spent", self.out.getvalue())
        # TEST is of a candidate at a commit that VALIDATION passed.
        for argv in (("good", "--commit", "b"), ("snoop", "--commit", "a")):
            self.assertEqual(self.call("test", *argv), 1)
        self.assertEqual(self.out.getvalue().count("`validate` hasn't passed"), 2)
        self.assertEqual(len(self.entries()), 2)
        # TEST here has 2 runs: no group of it is told, and the gate fails.
        self.assertEqual(self.call("test", "good", "--commit", "a"), 0, self.out.getvalue())
        self.assertIn("fail: too few runs", self.out.getvalue())
        self.assertIn("groups of fewer than 32 runs, left out", self.out.getvalue())
        self.assertEqual(self.call("test", "good", "--commit", "a"), 1)
        self.assertEqual(list((self.work / "runs").glob("*")), [])
        self.assertNotIn("worst", self.out.getvalue())
        self.assertNotRegex(self.out.getvalue(), r"r[vt]\d{15}")
        self.assert_no_truth()

    def logged(self):
        return [json.loads(x) for x in (self.corpus.private / "score" / "log.jsonl").read_text().splitlines()]

    def test_a_splits_replays_have_a_limit_that_grows_with_them(self):
        asked = []
        real = scorer.replay_dev.run_all

        def run_all(tasks, limit, cwd):
            asked.append((len(tasks), limit))
            real(tasks, limit, cwd)

        scorer.replay_dev.run_all = run_all
        try:
            self.assertEqual(self.call("run", "good", "--commit", "a", "--dry"), 0, self.out.getvalue())
        finally:
            scorer.replay_dev.run_all = real
        n, limit = asked[-1]
        self.assertEqual(n, 34 * 2 * 4)
        self.assertEqual(limit, scorer.replay_limit(n))
        # TEST's 1380 runs of some 17 nodes, replayed at 100 a second: several
        # times that.
        test = 1380 * 17 * 4
        self.assertGreater(scorer.replay_limit(test), 8 * test / 100)

    def test_what_a_killed_use_left_goes_at_the_next_call(self):
        self.gate()
        self.assertEqual(self.call("validate", "good", "--commit", "a"), 0, self.out.getvalue())
        # TEST's use, killed outright once its split is replayed.
        code = f"""
import os, signal, sys
sys.path[:0] = [{str(HERE)!r}, {str(HERE / "tests")!r}]
import scorer, test_replay
from pathlib import Path
scorer.Scorer.score = lambda *a: os.kill(os.getpid(), signal.SIGKILL)
s = scorer.Scorer(Path({str(self.corpus.private)!r}), Path({str(self.corpus.inputs)!r}), Path({str(self.work)!r}),
                  candidates=test_replay.Benches(Path({str(self.bench)!r})))
for kind in ("dev", "test"):
    try:
        s.use(kind, "good", "a", "n")
    except Exception as e:
        sys.exit(str(e))
"""
        for kind in ("dev", "test"):
            one = code.replace('("dev", "test")', f"({kind!r},)")
            got = subprocess.run([sys.executable, "-B", "-c", one], capture_output=True, text=True)
            self.assertEqual(got.returncode, -signal.SIGKILL, got.stderr)
            runs = self.work / "runs" / f"{kind}-01"
            self.assertTrue(list((runs / "ref").iterdir()))
            if kind == "dev":
                # The next call is the other checkout's.
                other = scorer.Scorer(self.corpus.private, self.corpus.inputs, self.root / "other-work",
                                      candidates=Benches(self.bench), out=self.out)
                other.show_ledger()
                self.assertEqual(sorted(p.name for p in runs.iterdir()), ["cand", "cand-blind"])
        other.show_ledger()
        self.assertFalse((self.work / "runs" / "test-01").exists())

    def test_nohups_ignored_hangup_stays_ignored(self):
        code = f"""
import runpy, signal, sys
signal.signal(signal.SIGHUP, signal.SIG_IGN)
sys.argv = ["replay.py", "--help"]
try:
    runpy.run_path({str(HERE / "replay.py")!r}, run_name="__main__")
except SystemExit:
    pass
print(signal.getsignal(signal.SIGHUP) == signal.SIG_IGN, signal.getsignal(signal.SIGTERM) == signal.SIG_IGN)
"""
        got = subprocess.run([sys.executable, "-B", "-c", code], capture_output=True, text=True, check=True)
        self.assertEqual(got.stdout.splitlines()[-1], "True False")

    def test_what_a_candidate_says_outside_dev_isnt_told(self):
        self.gate()
        for argv in (("validate", "leak", "--commit", "a", "--dry"), ("test", "leak", "--commit", "a", "--dry"),
                     ("validate", "leak", "--commit", "a")):
            self.assertEqual(self.call(*argv), 1, self.out.getvalue())
        out = self.out.getvalue()
        self.assertEqual(out.count("a replay failed (outside DEV"), 3)
        self.assertNotIn("quoted", out)
        self.assertNotIn("held-", out)
        entry, = self.entries()
        self.assertEqual(entry["status"], "failed")
        self.assertNotIn("quoted", json.dumps(entry))
        self.assert_no_truth()

    def test_no_use_is_charged_without_a_gate(self):
        for argv in (("run", "good", "--commit", "a", "--note", "n"), ("validate", "good", "--commit", "a"),
                     ("test", "good", "--commit", "a")):
            self.assertEqual(self.call(*argv), 1, self.out.getvalue())
        self.assertEqual(self.entries(), [])
        self.assertEqual(self.out.getvalue().count("no frozen gate"), 3)
        self.gate()

    def test_a_gate_is_frozen_before_the_first_use(self):
        self.scorer.ledger.path.parent.mkdir(exist_ok=True)
        self.scorer.ledger.append({"n": 1, "id": "dev-01", "kind": "dev", "status": "done"})
        self.assertEqual(self.call("freeze-gate", str(self.root / "gate.json")), 1)
        self.assertIn("a gate is frozen before the first one alone", self.out.getvalue())
        self.assertFalse((self.corpus.private / "score" / "gate.json").exists())

    def supplement(self, root, splits=("dev", "validation", "test", "ceiling"), n=3):
        """A supplement of `n` runs a split beside the corpus's, begun, with
        `splits` published; removed after the test."""
        extra = Corpus.__new__(Corpus)
        extra.private = self.corpus.private / "supplement"
        extra.inputs = self.corpus.inputs.with_name("inputs-supplement")
        self.addCleanup(shutil.rmtree, extra.private, True)
        self.addCleanup(shutil.rmtree, extra.inputs, True)
        extra.private.mkdir(mode=0o700)
        (extra.private / "meta.json").write_text("{}")
        runs = {}
        for split in splits:
            manifest = {}
            for k in range(n):
                rid = f"r{split[0]}9{k:014d}"
                runs[rid] = {"split": split, "name": f"{split}/more/{k}/push-read", "family": "more",
                             "stack": "tcp", "bucket": "off", "seed": 1, "exp": "push-read",
                             "env": {"UP_SCALE": "seed@30:0.5"}, "held_up": False, "held_kbit": False,
                             "variant": False}
                manifest[rid] = extra.run(split, rid, TRUTH)
            (extra.private / f"manifest-{split}.json").write_text(json.dumps(manifest))
            (extra.private / f"link-{split}.json").write_text("{}")
        (extra.private / "map.json").write_text(json.dumps({"runs": runs, "nodes": {}}))
        return extra

    def test_a_use_scores_the_supplement_s_runs_with_the_corpus_s(self):
        self.supplement(self.root)
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
        self.assert_no_truth()
        summary = json.loads((self.corpus.private / "score/uses/dev-01/summary.json").read_text())
        self.assertEqual(summary["runs"], 37)
        self.assertEqual(summary["groups"]["family"]["f"]["runs"], 34)
        entry, = self.entries()
        self.assertEqual(entry["pins"]["supplement_spec_sha256"], supplement_spec.SPEC_SHA)
        self.assertIn("supplement/dev", entry["pins"]["manifests"])
        self.assertIn("supplement/test", entry["pins"]["map"])
        manifest = self.corpus.private / "supplement" / "manifest-validation.json"
        manifest.write_bytes(manifest.read_bytes() + b" ")
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("supplement/validation's manifest isn't the one dev-01", self.out.getvalue())
        (self.corpus.private / "supplement" / "meta.json").unlink()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("the supplement's spec isn't the one dev-01", self.out.getvalue())
        self.assertEqual(len(self.entries()), 1)

    def test_a_supplement_begun_and_not_published_refuses(self):
        self.supplement(self.root, splits=("validation",))
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("the supplement's dev isn't published", self.out.getvalue())
        self.assertEqual(self.entries(), [])

    def test_the_gate_and_ceiling_export_wait_for_the_supplement(self):
        self.assertEqual(scorer.Scorer.supplement_splits, ("dev", "validation", "test", "ceiling"))
        self.supplement_splits = scorer.Scorer.supplement_splits
        self.scorer = self.made()
        gate = self.root / "gate.json"
        gate.write_text(json.dumps({"gated": [["seed", "filled"]]}))
        out = self.root / "ceiling"

        def refused(missing):
            for argv in (("freeze-gate", str(gate)), ("ceiling-export", "--out", str(out))):
                self.out.seek(0)
                self.out.truncate()
                self.assertEqual(self.call(*argv), 1, argv)
                self.assertIn(f"the supplement's {missing} isn't published", self.out.getvalue())
            self.assertFalse((self.corpus.private / "score" / "gate.json").exists())
            self.assertFalse((self.corpus.private / "score" / "log.jsonl").exists())
            self.assertFalse(out.exists())

        refused("dev, validation, test, ceiling")
        self.supplement(self.root, splits=("dev", "validation", "test"))
        refused("ceiling")
        shutil.rmtree(self.corpus.private / "supplement")
        shutil.rmtree(self.corpus.inputs.with_name("inputs-supplement"))
        self.supplement(self.root)
        self.assertEqual(self.call("freeze-gate", str(gate)), 0, self.out.getvalue())
        self.assertEqual(self.call("ceiling-export", "--out", str(out)), 0, self.out.getvalue())
        self.assertEqual(len(json.loads((out / "runs.json").read_text())), 5)

    def test_no_supplement_is_added_after_a_use(self):
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
        self.assertIsNone(self.entries()[0]["pins"]["supplement_spec_sha256"])
        self.supplement(self.root)
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("the supplement's spec isn't the one dev-01", self.out.getvalue())
        self.assertEqual(len(self.entries()), 1)

    def test_what_a_use_was_charged_against_stays(self):
        self.gate()
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
        ref = self.corpus.private / "score" / "reference"
        manifest = self.corpus.private / "manifest-validation.json"
        kept = {p: p.read_bytes() for p in (ref / "meter_bench", ref / "reference.json", manifest)}
        spec = corpus_spec.SPEC_SHA

        def refused(why):
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
            self.assertIn(why, self.out.getvalue())
            self.assertEqual(self.call("ceiling-export", "--out", str(self.root / "ceiling")), 1)
            self.assertEqual(len(self.entries()), 1)

        try:
            (ref / "meter_bench").chmod(0o700)
            (ref / "meter_bench").write_bytes(kept[ref / "meter_bench"] + b"\n")
            (ref / "reference.json").write_text(json.dumps(
                {"commit": "c" * 40, "sha256": hashlib.sha256((ref / "meter_bench").read_bytes()).hexdigest()}))
            refused("the reference isn't the one dev-01 was charged against")
            for p, data in kept.items():
                p.write_bytes(data)
            manifest.write_bytes(kept[manifest] + b" ")
            refused("validation's manifest isn't the one dev-01 was charged against")
            manifest.write_bytes(kept[manifest])
            mapped = self.corpus.private / "map.json"
            kept[mapped] = mapped.read_bytes()
            other = json.loads(kept[mapped])
            # A run of a split published later may come; one there is stays.
            other["runs"]["new"] = {}
            mapped.write_text(json.dumps(other))
            self.assertEqual(self.call("run", "good", "--commit", "a", "--dry"), 0, self.out.getvalue())
            other["runs"][sorted(json.loads(kept[manifest]))[0]]["family"] = "g"
            mapped.write_text(json.dumps(other))
            refused("the map's validation runs aren't those dev-01 was charged against")
            mapped.write_bytes(kept[mapped])
            corpus_spec.SPEC_SHA = "0" * 64
            refused("the corpus's spec isn't the one dev-01 was charged against")
        finally:
            corpus_spec.SPEC_SHA = spec
            for p, data in kept.items():
                p.write_bytes(data)

    def test_a_replays_memory_and_out_are_bounded(self):
        # The canary stops them: one allocates 2 GiB, one writes 256 MiB.
        self.refused("hog", "MemoryError")
        self.refused("fill", "No space left")

    def test_a_dirty_scorer_is_logged_as_dirty(self):
        asked = []

        def git(repo, *args):
            asked.append(args)
            return "abc\n" if args[0] == "rev-parse" else " M hack/meter-corpus/scores.py\n"

        real, scorer.dev_run.git = scorer.dev_run.git, git
        try:
            self.assertEqual(scorer.provenance(HERE), {"commit": "abc", "dirty": True})
        finally:
            scorer.dev_run.git = real
        self.assertIn("hack/meter-corpus", asked[1])

    def test_twenty_dev_uses(self):
        ledger = self.scorer.ledger
        for n in range(1, 21):
            ledger.append({"n": n, "id": f"dev-{n:02d}", "kind": "dev", "status": "failed"})
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertEqual(len(self.entries()), 20)
        # A line that isn't a use spends none, and nothing is charged while
        # it is there.
        ledger.path.write_text("{torn\n")
        self.assertEqual([ledger.left(k) for k in ("dev", "validation", "test")], [20, 2, 1])
        self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
        self.assertIn("nothing is charged until it is seen to", self.out.getvalue())
        ledger.append({"n": 1, "id": "dev-01", "kind": "dev", "status": "done"})
        self.assertEqual(ledger.path.read_text().splitlines()[0], "{torn")
        self.assertEqual((len(ledger.entries()), ledger.unreadable()), (1, 1))

    def refused(self, name, why):
        if not (self.corpus.private / "score" / "gate.json").exists():
            self.gate()
        self.assertEqual(self.call("run", name, "--commit", "a", "--note", "n"), 1, self.out.getvalue())
        self.assertIn(why, self.out.getvalue())
        self.assertIn("nothing is spent", self.out.getvalue())
        self.assertEqual(self.entries(), [])

    def test_a_candidate_that_reads_ahead_is_refused(self):
        self.refused("lookahead", "it reads later inputs")

    def test_a_candidate_that_isnt_deterministic_is_refused(self):
        self.refused("random", "a second replay isn't the first")

    def test_a_candidates_lines_are_a_reading_a_tick(self):
        self.refused("extra", "not a reading a tick")
        self.refused("words", "not readings")
        self.refused("crash", "down")

    def test_a_bench_whose_main_isnt_the_references_is_refused(self):
        self.gate()
        bench = self.root / "other.py"
        bench.write_text(self.bench.read_text().replace('out(main)', 'out(1)'))
        bench.chmod(0o755)
        s = self.made()
        s.candidates = Benches(bench)
        with self.assertRaisesRegex(Failed, "doesn't read main as the reference does"):
            s.use("dev", "good", "a", "n")

    def test_the_sandbox_shows_no_truth_repository_or_home(self):
        self.gate()
        self.assertEqual(self.call("run", "snoop", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
        # And the check says so of a path that is there.
        with self.assertRaisesRegex(Failed, "/usr/bin is there"):
            self.scorer.check_sandbox(Path("/usr/bin"))

    def test_a_missing_build_or_name_spends_nothing(self):
        for argv in (("good", "--commit", "missing", "--note", "n"), ("--note=n", "--commit", "a", "--", "-reference"),
                     ("good", "--commit", "a")):
            self.assertEqual(self.call("run", *argv), 1, self.out.getvalue())
        self.assertEqual(self.entries(), [])

    def test_changed_files_and_truth_that_doesnt_read_tell_no_value(self):
        self.gate()
        manifest = self.corpus.private / "manifest-dev.json"
        kept = manifest.read_bytes()
        rid = sorted(json.loads(kept))[3]
        truth = self.corpus.private / "truth" / "dev" / f"{rid}.json"
        whole = truth.read_bytes()
        try:
            truth.write_bytes(whole.replace(str(TRUTH).encode(), b'"%d"' % TRUTH))
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
            self.assertIn("its truth isn't the manifest's", self.out.getvalue())
            self.assertEqual(self.entries(), [])
            # A truth its manifest names and that doesn't score: the use is
            # spent, and what failed is told by its kind alone.
            wanted = json.loads(kept)
            wanted[rid]["truth"] = hashlib.sha256(truth.read_bytes()).hexdigest()
            manifest.write_text(json.dumps(wanted))
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
            self.assertIn(f"{rid}: scoring failed (TypeError); dev-01 is spent", self.out.getvalue())
            self.assertEqual(self.entries()[0]["status"], "failed")
            view = (self.corpus.private / "score" / "uses" / "dev-01" / "designer.txt").read_text()
            self.assertEqual(view, f"dev-01: good at {'a' * 8}\n\nthe use failed and is spent: there are no figures\n")
            self.assert_no_truth()
        finally:
            truth.write_bytes(whole)
            manifest.write_bytes(kept)

    @contextlib.contextmanager
    def competing(self, split, leftover):
        """Every run of `split` under another upload at both hosts for its
        whole length, which left each node `leftover`; its link figures are
        what its truth was."""
        kept = {p: p.read_bytes() for p in (self.corpus.private / f"manifest-{split}.json",
                                            self.corpus.private / f"link-{split}.json")}
        manifest = json.loads((self.corpus.private / f"manifest-{split}.json").read_text())
        links = {}
        try:
            for rid, entry in manifest.items():
                path = self.corpus.private / "truth" / split / f"{rid}.json"
                truth = json.loads(path.read_text())
                kept[path] = path.read_bytes()
                figures = {}
                for nid, node in truth["nodes"].items():
                    figures[nid] = [row[1] for row in node["rows"]]
                    node["competing"] = [[0, 60_000]]
                    for row in node["rows"]:
                        row[1] = leftover
                truth["competing"] = [0, 1]
                path.write_text(json.dumps(truth))
                entry["truth"] = hashlib.sha256(path.read_bytes()).hexdigest()
                to = self.corpus.private / "link" / split / f"{rid}.json"
                to.parent.mkdir(parents=True, exist_ok=True)
                to.write_text(json.dumps(figures))
                links[rid] = hashlib.sha256(to.read_bytes()).hexdigest()
            (self.corpus.private / f"manifest-{split}.json").write_text(json.dumps(manifest))
            (self.corpus.private / f"link-{split}.json").write_text(json.dumps(links))
            yield links
        finally:
            for p, data in kept.items():
                p.write_bytes(data)
            shutil.rmtree(self.corpus.private / "link", ignore_errors=True)

    def test_a_competing_upload_takes_nothing_off_the_truth(self):
        self.gate()
        with self.competing("dev", 13):
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 0, self.out.getvalue())
            self.assert_no_truth()
            groups = json.loads((self.corpus.private / "score/uses/dev-01/summary.json").read_text())["groups"]
            # `good` reads the link: right in the gated groups and the
            # competing ones, filled by the link's figure.
            for kind in ("role", "competing"):
                self.assertEqual(groups[kind]["seed filled"]["meters"]["candidate"]["abs_err"], 0, kind)
                self.assertNotIn("seed unfilled", groups[kind])
            self.assertEqual(self.entries()[0]["verdict"], [["seed filled", "pass"], ["relay filled", "pass"]])
            manifest = self.corpus.private / "link-dev.json"
            self.assertEqual(self.entries()[0]["pins"]["links"]["dev"], scorer.file_sha(manifest))
            # Other link figures than the use's: nothing more is charged.
            manifest.write_bytes(manifest.read_bytes() + b" ")
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
            self.assertIn("dev's link figures aren't those dev-01 was charged against", self.out.getvalue())
            self.assertEqual(len(self.entries()), 1)

    def test_a_split_without_its_link_figures_is_refused(self):
        self.gate()

        def refused(why):
            self.out.seek(0)
            self.out.truncate()
            self.assertEqual(self.call("run", "good", "--commit", "a", "--note", "n"), 1)
            self.assertIn(why, self.out.getvalue())
            self.assert_no_truth()
            self.assertEqual(self.entries(), [])

        manifest = self.corpus.private / "link-dev.json"
        with self.competing("dev", 13) as links:
            rid = sorted(links)[0]
            manifest.unlink()
            refused("dev has no link figures: `corpus.py link` makes them")
            manifest.write_text("{}")
            refused("link figures aren't those of a run with competing uploads")
            manifest.write_text(json.dumps(links))
            path = self.corpus.private / "link" / "dev" / f"{rid}.json"
            path.write_bytes(path.read_bytes() + b" ")
            refused(f"{rid}: its link figures aren't the link manifest's")
            path.unlink()
            refused(f"{rid}: no link figures")

    def test_ceiling_export_gives_the_link_s_figure(self):
        out = self.root / "ceiling"
        with self.competing("ceiling", 13):
            self.assertEqual(self.call("ceiling-export", "--out", str(out)), 0, self.out.getvalue())
            row = next((out / "truth").rglob("*.csv")).read_text().splitlines()[11].split(",")
            self.assertEqual((row[2], row[6], row[7]), (str(CEILING_TRUTH), "1", "1"))

    def test_the_reference_stays_once_a_use_is_charged(self):
        self.scorer.ledger.append({"n": 1, "id": "dev-01", "kind": "dev", "status": "done"})
        self.assertEqual(self.call("reference", "--commit", "b"), 1)
        self.assertIn("it stays", self.out.getvalue())

    def test_ceiling_export_is_ceilings_alone(self):
        out = self.root / "ceiling"
        for bad in (self.corpus.private / "x", self.corpus.inputs / "x", HERE / "x", scorer.REPO / "target" / "x"):
            self.assertEqual(self.call("ceiling-export", "--out", str(bad)), 1, str(bad))
            self.assertFalse(bad.exists())
        self.assertFalse((self.corpus.private / "score" / "log.jsonl").exists())
        self.assertEqual(self.call("ceiling-export", "--out", str(out)), 0, self.out.getvalue())
        text = ""
        for p in sorted(out.rglob("*")):
            if p.suffix == ".zst":
                text += subprocess.run(["zstd", "-dcq", p], capture_output=True, check=True, text=True).stdout
            elif p.is_file():
                text += p.read_text()
        self.assertIn(str(CEILING_TRUTH), text)
        self.assertNotIn(str(TRUTH), text)
        self.assertNotIn(str(TEST_TRUTH), text)
        self.assertEqual(sorted(json.loads((out / "runs.json").read_text())),
                         [f"rc{k:015d}" for k in range(2)])
        rows = next((out / "truth").rglob("*.csv")).read_text().splitlines()
        self.assertEqual(len(rows), 62)
        self.assertEqual(rows[0], "at_ns,t_ms,truth_bps,rate_bytes,scored,role,filled,competing,main,uplink")
        self.assertEqual(rows[11].split(",")[:5], [str(T0 + 10_000_000_000), "10000", str(CEILING_TRUTH),
                                                   str(CEILING_TRUTH), "1"])
        self.assertEqual(self.call("ceiling-export", "--out", str(out)), 1)
        self.assertEqual(self.entries(), [])
        self.assertEqual([(e["cmd"], e["out"]) for e in self.logged()], [("ceiling-export", str(out.resolve()))])


if __name__ == "__main__":
    unittest.main()
