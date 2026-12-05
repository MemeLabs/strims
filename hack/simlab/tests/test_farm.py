#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.farm: a quote runs farm.py estimate --json alone, and keeps it
quoted; only one approve starts farm.py run, detached, and a second, an
unknown id or a failed quote is refused; the run's exit finishes it. A
stand-in farm.py records what it's asked. The contract: this checkout's
farm.py estimate --json, over a stand-in aws CLI and a farm of its own,
prints one JSON object with Run.estimate's keys on stdout and on stderr
the text it prints without --json, and quote reads them. The S3 ledger
read by run: a run name's every use, or a run's since its controller
started (a line of that second its), an adopted instance's running total
less the largest it held before; a run's costs line holds its own, and a
quote's stored bytes a job skip interrupted runs' lines.

Live runs, this checkout's farm.py over a farm of its own (FARM): a run
is live while a process holds its lock, which makes no state dir (a run
whose build fails leaves none), and a second run of it is refused before
its builds; stop resolves its target to the live runs that are it or
include it, refuses none or several and a lock's PID the run didn't start,
and sends the one a single SIGINT, which a run takes from its start though
started with SIGINT ignored (in its builds it exits at once; once its
setup starts a host, through its cleanup), then prints its log until it
exits and lists the instances left with its exact tag; status lists the
live runs, and down --run terminates one run's instances alone. Stand-in
runs are processes named farm.py that hold the lock with farm.py's own
hold_run, or run its main (its builds stubbed, or its own over a binary
in place) with a stand-in --local worker.

Shared keys, this checkout's Run over a farm of its own: the jobs of one
key under several ids (arms whose binaries are the same bytes) run once,
as the run's first of them, and each gets its own line of that run, all
but the first's with `from`; a derived job waits on the job that runs its
source's key, and every job of its key takes what that took; the verify
copies are of as many keys, and count by job, as a rerun's lines do; a
job whose binary isn't built shares nothing. A testbed run's tables, a
stand-in testbed_tables', fold into a host's store as a test job's out
dir does, under its tables' key, sim, test and env, its cell, arm and
repeat, its row with the host's, and the flush lands in its sink; a
testbed_tables that fails leaves no tables and says why; the controller
writes a stored testbed run's line once its flush lands, naming its key
and source, and an unstored one's at once; report names the farm run
that holds a testbed matrix's stored runs and counts the unstored ones. A testbed run's estimate
prices a host per group of the cheapest type, its jobs timed by their
matrix's earlier runs or by run.sh's timing, and a set of two host_cores
is refused.

Boot failures, Run.run's loop over a stand-in fleet (AWS's calls, the
boots, the workers' syncs): a pool whose boots fail as the run's other
hosts run its jobs, with jobs queued, which keep it booting, is skipped
while those hosts finish the run, which ends as one whose boots passed;
once nothing is queued, instances still booting are retired as the last
jobs run, counting as no failed boot and skipping no pool, and nothing is
launched with nothing queued or waiting; a failure skips its pool, its
region's once two of its pools failed, its type's once two regions did,
until a boot there passes; boots failing three in a row with none up stop
the launches, and the run once none is left booting, exiting with its
undone jobs said. A POST's stalled TLS
handshake times out within s3sign's CONNECT_S, each address its host
resolves to connecting within its share of it; its TLS checks the
server's certificate and name, and reopens as TLS; the worker tries again
within its window.

AWS calls, farm.py's aws over a stand-in CLI: a call whose first try
times out connecting, or a describe that is throttled, goes through on its
next, with the same arguments (a launch's client token); one that keeps
failing so stops after AWS_RETRIES' tries; an AccessDenied, a 403 or any
other answer but a throttle or a service-side error (a listed code, or a
bare 5xx) fails at once, its code kept, as does a launch's throttle. A
launch that failed after a try went unanswered keeps the instance its
client token finds, else fails with its last answer and the token, as
does one whose last answer throttled or failed on the service's side,
and one with a final answer has none; Run.scale backs a region off for a
launch that failed unanswered past its tries, as for a throttle. A lost
launch's token is looked for at its region's budget readings: its
instance, found late (the describe lagged), is adopted while the run
wants capacity, and terminated once it wants none (nothing queued: only
the regions holding tokens are read); a reading begun LOST_LAUNCH_S
after the failure that misses it drops the token, and a failed one ages
nothing. Stdlib alone:

  python3 hack/simlab/tests/test_farm.py
"""

import argparse
import collections
import concurrent.futures as cf
import contextlib
import csv
import datetime
import functools
import http.server
import importlib.util
import io
import json
import os
import re
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

HACK = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HACK))

from simlab import farm, suite  # noqa: E402

FARM_PY = HACK / "sim-farm" / "farm.py"


def load_farm_py():
    """This checkout's hack/sim-farm/farm.py as a module of its own (it
    imports worker beside it). Its FARM is the main checkout's: each test
    points it at a directory of its own."""
    if str(FARM_PY.parent) not in sys.path:
        sys.path.insert(0, str(FARM_PY.parent))
    spec = importlib.util.spec_from_file_location("sim_farm_farm", FARM_PY)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


fp = load_farm_py()
KEYS = {"jobs", "have_rows", "timed", "work_slot_h", "boot_s", "instances", "slots", "slots_by_region",
        "model_wall_s", "model_cost", "past_runs", "wall_s", "cost", "s3_cost", "old_step_share", "taken"}

# farm.py as the tests ask it: each call's arguments (and whether it
# inherited SIMLAB_UV) appended to $FARM_CALLS; $FARM_MODE picks the answer.
STAND_IN = """\
import json, os, sys
with open(os.environ["FARM_CALLS"], "a") as f:
    f.write(json.dumps({"argv": sys.argv[1:], "uv": os.environ.get("SIMLAB_UV")}) + "\\n")
mode = os.environ.get("FARM_MODE", "ok")
if sys.argv[1] == "estimate":
    if mode == "fail":
        sys.exit("no instance type fits (families, sizes, slot_mem_gib, regions)")
    print("[12:00:00] r1: budget 256 vCPUs (quota 256, 0 in other spot instances)", file=sys.stderr)
    print("16 jobs to run (0 more have rows), about 2.8 min and $0.05", file=sys.stderr)
    print("16 jobs" if mode == "garbled" else json.dumps({"jobs": 16, "wall_s": 165, "cost": 0.05}))
elif sys.argv[1] == "run":
    print("running", flush=True)
    sys.exit(int(os.environ.get("FARM_RUN_EXIT", "0")))
"""

# The aws CLI's answers for an estimate in region r1: one zone, one
# instance type and its spot price, the quota, no other instances.
AWS = """\
#!/usr/bin/env python3
import json, sys
answer = {
    ("ec2", "describe-subnets"): {"Subnets": [{"SubnetId": "subnet-1", "VpcId": "vpc-1", "AvailabilityZone": "r1a"}]},
    ("ec2", "describe-instance-types"): {"InstanceTypes": [{"InstanceType": "c7a.16xlarge",
        "VCpuInfo": {"DefaultVCpus": 64, "DefaultCores": 32}, "MemoryInfo": {"SizeInMiB": 131072}}]},
    ("ec2", "describe-instance-type-offerings"): {"InstanceTypeOfferings": [{"InstanceType": "c7a.16xlarge",
        "Location": "r1a"}]},
    ("ec2", "describe-spot-price-history"): {"SpotPriceHistory": [{"InstanceType": "c7a.16xlarge",
        "AvailabilityZone": "r1a", "SpotPrice": "1.25"}]},
    ("service-quotas", "get-service-quota"): {"Quota": {"Value": 256}},
    ("ec2", "describe-instances"): {"Reservations": []},
}.get(tuple(sys.argv[1:3]))
if answer is None:
    sys.exit(f"An error occurred (StandIn) when calling {sys.argv[1:3]}")
print(json.dumps(answer))
"""

MATRIX = """\
package = "strims-ppspp"
target = "sim"
test = "sim_job"
slot_mem_gib = 3
[arms]
a = "HEAD"
[env]
SIM_VIEWERS = "8"
[axes]
SIM_SEED = ["2001", "2002", "2003"]
"""


def wait_for(fn, timeout_s=120.0):
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout_s:
        got = fn()
        if got:
            return got
        time.sleep(0.05)
    raise AssertionError(f"not within {timeout_s} s")


class StandIn(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.farm_py = self.dir / "farm.py"
        self.farm_py.write_text(STAND_IN)
        self.calls_file = self.dir / "calls.jsonl"
        self.matrices = []
        for i, cell in enumerate(("calm", "storm")):
            m = self.dir / "matrices" / f"s0abcd-{i:02d}.toml"
            m.parent.mkdir(exist_ok=True)
            m.write_text(f"# sim-suite farm s0abcd: {cell}, why\n")
            self.matrices.append(suite.Matrix(str(m), cell, {"SIM_VIEWERS": "8"}))
        self.paths = [m.path for m in self.matrices]
        env = mock.patch.dict(os.environ, {"FARM_CALLS": str(self.calls_file), "SIMLAB_UV": "1"})
        env.start()
        self.addCleanup(env.stop)
        self.regs = farm.Regenerations(self.dir / "regenerate", farm_py=self.farm_py, python=sys.executable)

    def calls(self):
        if not self.calls_file.exists():
            return []
        return [json.loads(line) for line in self.calls_file.read_text().splitlines()]

    def runs(self):
        return [c for c in self.calls() if c["argv"][0] == "run"]

    def finished(self, id):
        r = self.regs.get(id)
        return r if r["state"] == "finished" else None

    def test_quote_runs_nothing_until_one_approve(self):
        q = farm.quote(self.matrices, self.regs)
        self.assertEqual((q.estimate, q.error), ({"jobs": 16, "wall_s": 165, "cost": 0.05}, None))
        self.assertEqual(q.text, "[12:00:00] r1: budget 256 vCPUs (quota 256, 0 in other spot instances)\n"
                                 "16 jobs to run (0 more have rows), about 2.8 min and $0.05")
        self.assertEqual(q.matrices, self.paths)
        self.assertEqual([c["argv"] for c in self.calls()], [["estimate", "--json", *self.paths]])
        r = self.regs.get(q.id)
        self.assertEqual(r["state"], "quoted")
        self.assertEqual((r["quote"], r["estimate"], r["matrices"]), (q.text, q.estimate, self.paths))
        self.assertNotIn("log_tail", r)
        # Nothing runs without the approve: not a read, another quote or the
        # server saving the request beside it.
        self.regs.save({**r, "exp_id": "e1", "cells": ["calm", "storm"], "arms": ["base", "new"],
                        "seeds": [2001, 2002], "commands": [], "warnings": ["storm: env differs"]})
        farm.quote(self.matrices[:1], self.regs)
        self.regs.get(q.id)
        time.sleep(0.3)
        self.assertEqual(self.runs(), [])

        a = farm.approve(q.id, self.regs)
        self.assertEqual(a.log, str(self.dir / "regenerate" / f"{q.id}.log"))
        r = self.regs.get(q.id)
        self.assertIn(r["state"], ("running", "finished"))
        self.assertEqual((r["pid"], r["log"], r["exp_id"], r["warnings"]), (a.pid, a.log, "e1", ["storm: env differs"]))
        self.assertTrue(r["approved_at"].endswith("Z"))
        r = wait_for(lambda: self.finished(q.id))
        self.assertEqual(r["code"], 0)
        self.assertEqual(r["log_tail"], ["running", ""])
        self.assertEqual(self.runs(), [{"argv": ["run", *self.paths], "uv": None}])
        saved = json.loads((self.dir / "regenerate" / f"{q.id}.json").read_text())
        self.assertNotIn("log_tail", saved)
        self.assertEqual(saved["state"], "finished")

    def test_a_second_approve_is_refused(self):
        q = farm.quote(self.paths, self.regs)
        farm.approve(q.id, self.regs)
        for regs in (self.regs, farm.Regenerations(self.dir / "regenerate", farm_py=self.farm_py)):
            with self.assertRaises(farm.QuoteError) as e:
                farm.approve(q.id, regs)
            self.assertEqual(e.exception.status, 409)
        wait_for(lambda: self.finished(q.id))
        with self.assertRaises(farm.QuoteError) as e:
            farm.approve(q.id, self.regs)
        self.assertEqual(e.exception.status, 409)
        self.assertEqual(len(self.runs()), 1)

    def test_a_record_quoted_again_after_its_approve_is_refused(self):
        # The log is made once: a record put back to quoted (another
        # process's stale copy) doesn't start a second run.
        q = farm.quote(self.paths, self.regs)
        stale = self.regs.get(q.id)
        farm.approve(q.id, self.regs)
        wait_for(lambda: self.finished(q.id))
        self.regs.save(stale)
        with self.assertRaises(farm.QuoteError) as e:
            farm.approve(q.id, self.regs)
        self.assertEqual(e.exception.status, 409)
        self.assertEqual(len(self.runs()), 1)

    def test_unknown_ids(self):
        for id in ("nope", "../regenerate/x", "", None):
            with self.assertRaises(farm.QuoteError) as e:
                farm.approve(id, self.regs)
            self.assertEqual(e.exception.status, 404)
            self.assertIsNone(self.regs.get(id))
        self.assertEqual(self.calls(), [])

    def test_a_failed_estimate_is_kept_and_never_runs(self):
        with mock.patch.dict(os.environ, {"FARM_MODE": "fail"}):
            q = farm.quote(self.paths, self.regs)
        self.assertIsNone(q.estimate)
        self.assertEqual(q.error, "farm.py estimate: exit 1: no instance type fits (families, sizes, "
                                  "slot_mem_gib, regions)")
        with mock.patch.dict(os.environ, {"FARM_MODE": "garbled"}):
            g = farm.quote(self.paths, self.regs)
        self.assertIsNone(g.estimate)
        self.assertRegex(g.error, "printed no JSON object: '16 jobs")
        for id in (q.id, g.id):
            self.assertEqual(self.regs.get(id)["state"], "failed")
            with self.assertRaises(farm.QuoteError) as e:
                farm.approve(id, self.regs)
            self.assertEqual(e.exception.status, 409)
        none = farm.quote([], self.regs)
        self.assertEqual((none.error, self.regs.get(none.id)["state"]), ("no matrices to quote", "failed"))
        self.assertEqual(self.runs(), [])

    def test_a_run_ends_with_its_code(self):
        q = farm.quote(self.paths, self.regs)
        with mock.patch.dict(os.environ, {"FARM_RUN_EXIT": "3"}):
            farm.approve(q.id, self.regs)
        self.assertEqual(wait_for(lambda: self.finished(q.id))["code"], 3)

    def test_a_run_another_process_started_finishes_once_it_has_gone(self):
        q = farm.quote(self.paths, self.regs)
        p = subprocess.Popen([sys.executable, "-c", "pass"])
        p.wait()
        self.regs.save({**self.regs.get(q.id), "state": "running", "pid": p.pid})
        r = self.regs.get(q.id)
        self.assertEqual((r["state"], r["code"]), ("finished", None))
        self.regs.save({**r, "state": "running", "pid": os.getpid(), "code": 0})
        self.assertEqual(self.regs.get(q.id)["state"], "running")

    def test_ids_are_twelve_url_safe_characters(self):
        ids = {farm.quote(self.paths, self.regs).id for _ in range(3)}
        self.assertEqual(len(ids), 3)
        for id in ids:
            self.assertRegex(id, r"^[A-Za-z0-9_-]{12}$")
            self.assertRegex(self.regs.get(id)["created_at"], r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$")


# A live run as stop sees one: a process named farm.py, run as `farm.py run
# M...`, that takes the run's lock with this checkout's hold_run in
# $STAND_IN_FARM, logs to its first matrix's farm.log, records each signal
# in $STAND_IN_OUT/signals as it comes, and after a SIGINT logs its cleanup
# ($STAND_IN_LINES, |-separated) over $STAND_IN_LINGER s, or once the file
# $STAND_IN_HOLD names is there, and exits. Its waits run out only well past
# what a loaded machine takes.
STAND_IN_RUN = """\
import importlib.util, os, signal, sys, time
from pathlib import Path
real = Path(os.environ["REAL_FARM_PY"])
sys.path.insert(0, str(real.parent))
spec = importlib.util.spec_from_file_location("farm_under_test", real)
fp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fp)
fp.FARM = Path(os.environ["STAND_IN_FARM"])
out = Path(os.environ["STAND_IN_OUT"])
ms = [a for a in sys.argv[sys.argv.index("run") + 1:] if not a.startswith("--")]
got = []

def on(sig, _):
    got.append(sig)
    with (out / "signals").open("a") as f:
        f.write(signal.Signals(sig).name + "\\n")

signal.signal(signal.SIGINT, on)
fp.hold_run("+".join(sorted(ms)), ms)
log = fp.FARM / ms[0] / "farm.log"
log.parent.mkdir(parents=True, exist_ok=True)

def say(msg):
    with log.open("a") as f:
        f.write(f"[00:00:00] {msg}\\n")

say("running")
deadline = time.monotonic() + 300
while not got and time.monotonic() < deadline:
    time.sleep(0.02)
if not got:
    sys.exit(1)
say("interrupted")
hold = os.environ.get("STAND_IN_HOLD")
if hold:
    deadline = time.monotonic() + 300
    while not Path(hold).exists() and time.monotonic() < deadline:
        time.sleep(0.02)
else:
    time.sleep(float(os.environ.get("STAND_IN_LINGER", "0.6")))
for line in filter(None, os.environ.get("STAND_IN_LINES", "").split("|")):
    say(line)
time.sleep(0.2)
sys.exit(130)
"""

# farm.py's own main over the test's farm: GIT_DIR makes the test's
# repository the main checkout, so every path of farm.py's state and config
# is the test's. $STAND_IN_BUILD picks the builds: "wait" (record the build,
# wait 300 s for a signal, fail), "fail" (record it, fail at once) or "real"
# (farm.py's own, of a binary put in place, which it keeps). The run leaves
# out the DuckDB CLI, and its --local worker is a stand-in that records a
# SIGTERM; once the worker is up the setup waits for a signal (300 s at
# most), which then comes as the setup starts a host. The waits are the
# test's to end: a loaded machine takes seconds to start a process.
RUN_DRIVER = """\
import importlib.util, os, subprocess, sys, time
from pathlib import Path
real = Path(os.environ["REAL_FARM_PY"])
sys.path.insert(0, str(real.parent))
spec = importlib.util.spec_from_file_location("farm_under_test", real)
fp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fp)
assert fp.FARM == Path(os.environ["STAND_IN_FARM"]), fp.FARM
out = Path(os.environ["STAND_IN_OUT"])
mode = os.environ.get("STAND_IN_BUILD", "wait")
WORKER = '''
import signal, sys, time
from pathlib import Path
out = Path(sys.argv[1])

def term(*_):
    (out / "worker-terminated").write_text("SIGTERM")
    sys.exit(0)

signal.signal(signal.SIGTERM, term)
(out / "worker-ready").write_text("")
time.sleep(60)
'''

def build(m):
    with (out / "built").open("a") as f:
        f.write(f"{os.getpid()} {m.name}\\n")
    if mode == "fail":
        sys.exit("the build stub fails")
    time.sleep(300)
    sys.exit("the build stub's wait ran out: no SIGINT came")

def start_local(self, h):
    w = subprocess.Popen([sys.executable, "-c", WORKER, str(out)])
    self.serves.append(w)
    while not (out / "worker-ready").exists():
        time.sleep(0.02)
    with (out / "launched").open("a") as f:
        f.write(f"{w.pid}\\n")
    deadline = time.monotonic() + 300
    while not self.deferred and time.monotonic() < deadline:
        time.sleep(0.02)

if mode == "real":
    for arg in sys.argv[2:]:
        if arg.endswith(".toml"):
            m = fp.Matrix(arg)
            m.resolve()
            fp.BIN.mkdir(parents=True, exist_ok=True)
            for source in m.sources.values():
                (fp.BIN / m.bin_name(source)).write_text("#!/bin/sh\\n")
else:
    fp.build = build
fp.Run.ship_duckdb = lambda self: None
fp.Run.start_local = start_local
sys.exit(fp.main())
"""


class Live(unittest.TestCase):
    """farm.py's live runs, stop and down --run, over a FARM of the test's
    own; the aws CLI is never called (farm_instances is a stand-in)."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-live-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.farm = self.dir / "target" / "sim-farm"
        self.farm.mkdir(parents=True)
        for name, value in (("FARM", self.farm), ("sweep_regions", lambda rs: sorted(set(rs))),
                            ("farm_instances", self.no_aws)):
            p = mock.patch.object(fp, name, value)
            p.start()
            self.addCleanup(p.stop)
        self.n = 0

    @staticmethod
    def no_aws(region, run):
        raise AssertionError(f"an aws call in {region} for {run}")

    def stand_in(self, *argv, script=STAND_IN_RUN, ignore_sigint=False, base=None, **env):
        """A stand-in farm.py run of argv, and the directory it records in."""
        self.n += 1
        d = self.dir / f"stand-in-{self.n}"
        d.mkdir()
        (d / "farm.py").write_text(script)
        p = subprocess.Popen(
            [sys.executable, str(d / "farm.py"), "run", *argv],
            env=(base or os.environ) | {"REAL_FARM_PY": str(FARM_PY), "STAND_IN_FARM": str(self.farm),
                                        "STAND_IN_OUT": str(d), **env},
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
            preexec_fn=(lambda: signal.signal(signal.SIGINT, signal.SIG_IGN)) if ignore_sigint else None,
        )
        self.addCleanup(p.stderr.close)
        self.addCleanup(lambda: p.poll() is None and (p.kill(), p.wait()))
        return p, d

    def driven(self, *flags, **env):
        """RUN_DRIVER's `farm.py run` of a matrix of the test's own, over a
        git repository of the test's own (one empty commit, HEAD the
        matrix's arm) as the main checkout, and the directory it records in."""
        base = {k: v for k, v in os.environ.items() if not k.startswith(("AWS_", "GIT_"))}
        base |= {"GIT_DIR": str(self.dir / ".git"), "GIT_CONFIG_NOSYSTEM": "1", "HOME": str(self.dir),
                 "SIM_DB_ROOT": str(self.dir / "sim-db")}
        if not (self.dir / ".git").exists():
            for cmd in (["init", "-q"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q",
                                         "--allow-empty", "-m", "x"]):
                subprocess.run(["git", *cmd], cwd=self.dir, env=base, check=True)
            (self.dir / "m-00.toml").write_text(MATRIX)
        return self.stand_in(str(self.dir / "m-00.toml"), "--local", *flags, script=RUN_DRIVER, base=base, **env)

    def worker_gone(self, d):
        """Kills the stand-in workers a driven run launched that are still up."""
        def kill():
            with contextlib.suppress(OSError):
                for pid in map(int, (d / "launched").read_text().split()):
                    if fp.proc_argv(pid)[-1:] == [str(d)]:
                        with contextlib.suppress(OSError):
                            os.kill(pid, signal.SIGKILL)
        self.addCleanup(kill)

    def live(self, name, p):
        """Waits for run `name` to be live, held by p, and returns it."""
        return wait_for(lambda: next((r for r in fp.live_runs() if r.name == name and r.pid == p.pid), None))

    @staticmethod
    def signals(d):
        f = d / "signals"
        return f.read_text().split() if f.exists() else []

    @staticmethod
    def call(fn, *args, **kwargs):
        """fn's result and what it printed, in 120 s: a stop that waits on
        longer fails."""
        def late(*_):
            raise TimeoutError("not within 120 s")

        out = io.StringIO()
        was = signal.signal(signal.SIGALRM, late)
        signal.alarm(120)
        try:
            with contextlib.redirect_stdout(out):
                got = fn(*args, **kwargs)
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, was)
        return got, out.getvalue()

    def test_a_run_is_live_while_a_process_holds_its_lock(self):
        fd = fp.hold_run("m1+m2", ["m1", "m2"])
        [r] = fp.live_runs()
        self.assertEqual((r.name, r.pid, r.start, r.checkout, r.matrices),
                         ("m1+m2", os.getpid(), fp.proc_start(os.getpid()), str(fp.ROOT), ["m1", "m2"]))
        self.assertEqual(r.lock, self.farm / "live" / "m1+m2.pid")
        # The lock makes no state dir: those are the run's loop's.
        self.assertEqual(os.listdir(self.farm), ["live"])
        os.close(fd)
        # The file stays, naming this process, alive and started then: a
        # lock no process holds is a run that ended.
        self.assertEqual(json.loads(r.lock.read_text())["pid"], os.getpid())
        self.assertEqual(fp.live_runs(), [])
        self.assertEqual(self.call(fp.stop, "m1", lambda: []), (1, "no live run is or includes m1\n"))

    def test_a_target_resolves_to_the_live_runs_that_are_it_or_include_it(self):
        for name, ms in (("a+b", ["a", "b"]), ("b+c", ["b", "c"]), ("d", ["d"]),
                         ("f+2more-0123abcd", ["f", "g", "h"])):
            self.addCleanup(os.close, fp.hold_run(name, ms))
        os.close(fp.hold_run("e", ["e"]))
        runs = fp.live_runs()
        self.assertEqual([r.name for r in runs], ["a+b", "b+c", "d", "f+2more-0123abcd"])
        for target, want in (("a+b", ["a+b"]), ("a", ["a+b"]), ("b", ["a+b", "b+c"]),
                             ("hack/sim-farm/matrices/c.toml", ["b+c"]), ("c.toml", ["b+c"]), ("d", ["d"]),
                             ("g", ["f+2more-0123abcd"]), ("e", []), ("a+c", []), ("x", [])):
            self.assertEqual([r.name for r in fp.live_of(target, runs)], want, target)

    def test_stop_refuses_a_matrix_two_live_runs_include(self):
        p1, d1 = self.stand_in("a", "b", "--local")
        p2, d2 = self.stand_in("c", "b", "--local")
        r1, r2 = self.live("a+b", p1), self.live("b+c", p2)
        code, out = self.call(fp.stop, "b", lambda: [])
        self.assertEqual(code, 2)
        self.assertEqual(out, f"2 live runs include b; stopping none. Name the run to stop:\n"
                              f"  a+b  pid {p1.pid}  started {r1.started}  from {fp.ROOT}\n"
                              f"  b+c  pid {p2.pid}  started {r2.started}  from {fp.ROOT}\n")
        time.sleep(0.3)
        self.assertEqual((self.signals(d1), self.signals(d2)), ([], []))
        # Each by its name.
        for name, p, d in (("a+b", p1, d1), ("b+c", p2, d2)):
            self.assertEqual(self.call(fp.stop, name, lambda: [])[0], 0)
            self.assertEqual((p.wait(120), self.signals(d)), (130, ["SIGINT"]))
        self.assertEqual(fp.live_runs(), [])

    def test_stop_refuses_a_pid_the_run_did_not_start(self):
        p, d = self.stand_in("m1", "--local")
        r = self.live("m1", p)
        rec = json.loads(r.lock.read_text())
        dead = subprocess.Popen([sys.executable, "-c", "pass"])
        dead.wait()
        other = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (other.kill(), other.wait()))
        wait_for(lambda: fp.proc_argv(other.pid) == ["sleep", "60"])
        # The file rewritten in place, its lock still held: its PID given
        # since to another farm.py run, to another process, or to none.
        for pid, start, why in ((p.pid, rec["start"] + 1, f"PID {p.pid} started at another time than the run's "
                                                          "process: another process, given its PID"),
                                (other.pid, fp.proc_start(other.pid), f"PID {other.pid} isn't a farm.py run: sleep 60"),
                                (dead.pid, rec["start"], f"PID {dead.pid} isn't running")):
            r.lock.write_text(json.dumps({**rec, "pid": pid, "start": start}) + "\n")
            code, out = self.call(fp.stop, "m1", lambda: [])
            self.assertEqual(code, 1)
            self.assertTrue(out.startswith(f"m1: not signalled: {why}"), out)
        time.sleep(0.3)
        self.assertEqual(self.signals(d), [])
        self.assertEqual((p.poll(), other.poll()), (None, None))

    def test_a_second_run_of_a_live_run_is_refused(self):
        p, d = self.stand_in("m1", "m2", "--local")
        r = self.live("m1+m2", p)
        with self.assertRaises(SystemExit) as e:
            fp.hold_run("m1+m2", ["m1", "m2"])
        self.assertRegex(str(e.exception.code), rf"^m1\+m2 is live, and runs once at a time: m1\+m2  pid {p.pid}  ")
        self.assertEqual(fp.holder(r.lock), r)
        # A run that shares a matrix is another run.
        os.close(fp.hold_run("m1", ["m1"]))
        self.assertEqual(self.signals(d), [])

    def test_a_run_takes_its_lock_before_its_builds_and_sigint_from_its_start(self):
        # Started where SIGINT is ignored, as a non-interactive shell's
        # background job is.
        p, d = self.driven(ignore_sigint=True)
        wait_for(lambda: (d / "built").exists())
        self.live("m-00", p)
        p2, d2 = self.driven()
        _, err = p2.communicate(timeout=120)
        self.assertEqual(p2.returncode, 1)
        self.assertRegex(err, rf"m-00 is live, and runs once at a time: m-00  pid {p.pid}  ")
        self.assertFalse((d2 / "built").exists())
        # A signal in the builds stops the run at once: it has started no
        # host, and its loop no state dir.
        code, out = self.call(fp.stop, "m-00", lambda: [])
        self.assertEqual(code, 0, out)
        self.assertEqual(p.wait(120), 130)
        self.assertIn("interrupted before the run started a host: nothing to clean up", p.stderr.read())
        self.assertEqual((d / "built").read_text(), f"{p.pid} m-00\n")
        self.assertEqual(os.listdir(self.farm), ["live"])

    def test_a_run_whose_build_fails_makes_no_state_dir(self):
        p, d = self.driven(STAND_IN_BUILD="fail")
        _, err = p.communicate(timeout=120)
        self.assertEqual((p.returncode, err), (1, "the build stub fails\n"))
        self.assertEqual((d / "built").read_text(), f"{p.pid} m-00\n")
        # simlab.suite.farm_started reads a matrix's state dir as the run
        # having started: the lock, in live/, makes none.
        self.assertEqual(os.listdir(self.farm), ["live"])
        self.assertEqual(fp.live_runs(), [])

    def test_a_signal_once_the_setup_starts_a_host_goes_through_the_cleanup(self):
        # farm.py's own builds (of a binary in place), Run and its setup;
        # the --local worker a stand-in.
        p, d = self.driven(STAND_IN_BUILD="real")
        self.worker_gone(d)
        wait_for(lambda: (d / "launched").exists())
        code, out = self.call(fp.stop, "m-00", lambda: [])
        self.assertEqual(code, 0, out)
        self.assertEqual(p.wait(120), 130)
        # The cleanup stopped the worker the setup started, and logged.
        self.assertEqual((d / "worker-terminated").read_text(), "SIGTERM")
        self.assertNotIn("interrupted before", p.stderr.read())
        log = (self.farm / "m-00" / "farm.log").read_text()
        self.assertRegex(log, r"\] a signal came as the run set up its hosts; stopping\n\[[\d:]+\] interrupted\n")
        self.assertIn("a signal came as the run set up its hosts; stopping\n", out)

    def test_stop_signals_the_one_live_run_once_and_waits_for_it(self):
        p, d = self.stand_in("m1", "m2", "--local", STAND_IN_LINES="winding down|done")
        self.live("m1+m2", p)
        code, out = self.call(fp.stop, "m2", lambda: self.fail("a --local run's regions"))
        self.assertEqual(code, 0)
        # It has exited, and stop printed its log from the signal on. Its
        # lock goes as it exits, a moment before its exit status is there.
        self.assertEqual(fp.live_runs(), [])
        self.assertEqual((p.wait(120), self.signals(d)), (130, ["SIGINT"]))
        self.assertTrue(out.startswith(f"m1+m2: sent SIGINT to farm.py run {p.pid} (started "), out)
        self.assertTrue(out.endswith(
            f"m1+m2: waiting while it cleans up; its log ({self.farm / 'm1' / 'farm.log'}):\n"
            "[00:00:00] interrupted\n[00:00:00] winding down\n[00:00:00] done\n"
            "m1+m2: exited\na --local run launches no instances\n"), out)
        self.assertEqual(fp.live_runs(), [])

    def test_stop_lists_the_instances_left_with_the_runs_exact_tag(self):
        p, d = self.stand_in("m1", STAND_IN_LINES="leaving 1 interrupted instances for AWS to reclaim: i-2")
        self.live("m1", p)
        asked = []

        def instances(region, run):
            asked.append((region, run))
            return [{"InstanceId": iid, "State": {"Name": state}, "Tags": [{"Key": fp.TAG, "Value": tag}]}
                    for iid, state, tag in (("i-1", "running", "m1"), ("i-2", "running", "m1"),
                                            ("i-3", "shutting-down", "m1"), ("i-9", "running", "m1+m9"))]

        with mock.patch.object(fp, "farm_instances", instances):
            code, out = self.call(fp.stop, "m1", lambda: ["r1"])
        self.assertEqual((code, asked, self.signals(d)), (3, [("r1", "m1")], ["SIGINT"]))
        self.assertTrue(out.endswith(
            "m1: exited\n  i-1  r1  running\n  i-2  r1  running  interrupted: AWS reclaims it\n"
            "1 instances tagged m1 are left: `python3 hack/sim-farm/farm.py down --run m1` terminates them, "
            "the interrupted ones too\n"), out)

        p, d = self.stand_in("m1")
        self.live("m1", p)
        with mock.patch.object(fp, "farm_instances", lambda region, run: []):
            code, out = self.call(fp.stop, "m1", lambda: ["r1"])
        self.assertEqual(code, 0)
        self.assertTrue(out.endswith("m1: exited\nno instance tagged m1 is left\n"), out)

    def test_no_wait_returns_while_the_run_cleans_up(self):
        # Its cleanup lasts until the test lets it end (STAND_IN_HOLD).
        p, d = self.stand_in("m1", "--local", STAND_IN_HOLD=str(self.dir / "cleaned-up"))
        self.live("m1", p)
        code, out = self.call(fp.stop, "m1", lambda: [], wait=False)
        self.assertEqual(code, 0)
        self.assertIn("m1: not waiting; its cleanup goes on", out)
        wait_for(lambda: self.signals(d))
        self.assertEqual([r.name for r in fp.live_runs()], ["m1"])
        (self.dir / "cleaned-up").touch()
        self.assertEqual(p.wait(120), 130)
        self.assertEqual((self.signals(d), fp.live_runs()), (["SIGINT"], []))

    def test_status_lists_the_live_runs(self):
        self.assertEqual(self.call(fp.status, None, []), (0, "no live runs\n"))
        p, _ = self.stand_in("m1", "m2", "--local")
        r = self.live("m1+m2", p)
        self.assertEqual(self.call(fp.status, None, []),
                         (0, f"live runs:\n  m1+m2  pid {p.pid}  started {r.started}  from {fp.ROOT}\n"))
        self.assertRegex(r.started, r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d ")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fp.say_live(fp.live_of("m2", fp.live_runs()), "m2")
            fp.say_live(fp.live_of("m3", fp.live_runs()), "m3")
        self.assertEqual(out.getvalue(), f"live runs that include m2:\n  {r.line()}\nno live run includes m3\n")

    def test_down_run_terminates_the_run_of_that_name_alone(self):
        tags = {"i-1": "m1", "i-2": "m1+m2", "i-3": "m2"}
        asked, gone = [], []

        # Every instance, whatever tag the listing asks for (a tag filter's
        # values take wildcards): down holds each to the run's name too.
        def instances(region, run):
            asked.append(run)
            return [{"InstanceId": i, "State": {"Name": "running"}, "Tags": [{"Key": fp.TAG, "Value": t}]}
                    for i, t in tags.items()]

        with mock.patch.object(fp, "farm_instances", instances), \
                mock.patch.object(fp, "terminate", lambda region, ids: gone.append(sorted(ids))):
            self.assertEqual(self.call(fp.down, "m1", ["r1"], exact=True), (0, "r1: terminating 1 instances\n"))
            self.assertEqual(self.call(fp.down, "m1", ["r1"]), (0, "r1: terminating 2 instances\n"))
        self.assertEqual((asked, gone), (["m1", None], [["i-1"], ["i-1", "i-2"]]))


def farm_of(repo):
    """This checkout's farm.py as a module whose main checkout is the git
    repository `repo` (GIT_DIR, which its git calls read too: set it while
    the module runs), so its state, binaries and config are repo's."""
    with mock.patch.dict(os.environ, {"GIT_DIR": str(repo / ".git")}):
        spec = importlib.util.spec_from_file_location("sim_farm_farm_keys", FARM_PY)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
    return mod


# A sweep of three seeds whose X=b jobs wait on their X=a jobs and take
# STRIMS_SIM_Y from that row's frames.
KEYED = """\
package = "strims-sim"
target = "scenarios"
test = "sweep"
[arms]
{arms}
[env]
STRIMS_SIM_JOB = "1"
[axes]
STRIMS_SIM_SEED = ["1", "2", "3"]
STRIMS_SIM_X = ["a", "b"]
[[derive]]
when = {{ STRIMS_SIM_X = "b" }}
from = {{ STRIMS_SIM_X = "a" }}
set = {{ STRIMS_SIM_Y = "frames" }}
[report]
columns = ["{column}"]
"""


class SharedKeys(unittest.TestCase):
    """Jobs of one key under several ids: arms old and new of k-00 and arm
    other of k-01 build from commits whose sources differ (crates/x) into
    binaries of the same bytes, so a job of each arm shares its key with
    the others' of its environment. The run's first job of a key runs for
    all of them: each gets its own line, of the flush that one run landed
    in, all but the first's with `from` naming k-00; what a derived job
    waits on, takes and keeps, the verify copies, the binaries shipped and
    the priors follow the job that runs."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-keys-")
        self.addCleanup(tmp.cleanup)
        self.dir = d = Path(tmp.name)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env |= {"GIT_DIR": str(d / ".git"), "GIT_WORK_TREE": str(d), "GIT_CONFIG_NOSYSTEM": "1",
                "HOME": str(d), "SIM_DB_ROOT": str(d / "sim-db")}
        p = mock.patch.dict(os.environ, env, clear=True)
        p.start()
        self.addCleanup(p.stop)
        subprocess.run(["git", "init", "-q"], cwd=d, check=True)
        (d / "crates").mkdir()
        self.commits = {}
        for arm in ("old", "new", "other"):
            (d / "crates" / "x").write_text(arm)
            for cmd in (["add", "crates"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", arm]):
                subprocess.run(["git", *cmd], cwd=d, check=True)
            self.commits[arm] = subprocess.run(["git", "rev-parse", "HEAD"], cwd=d, check=True,
                                               capture_output=True, text=True).stdout.strip()
        self.fp = farm_of(d)
        self.assertEqual(self.fp.FARM, d / "target" / "sim-farm")
        self.path = {}
        for name, arms, column in (("k-00", ("old", "new"), "delivery:mean"),
                                   ("k-01", ("other",), "lag_p50_ms:median"),
                                   ("k-02", ("old", "new"), "delivery:mean")):
            self.path[name] = d / f"{name}.toml"
            self.path[name].write_text(KEYED.format(
                arms="\n".join(f'{a} = "{self.commits[a]}"' for a in arms), column=column))
        self.fp.BIN.mkdir(parents=True)
        self.ms = [self.matrix("k-00"), self.matrix("k-01")]
        self.bins = sorted({m.bin_name(s) for m in self.ms for s in m.sources.values()})
        self.assertEqual(len(self.bins), 3)
        for b in self.bins:
            (self.fp.BIN / b).write_text("#!/bin/sh\n")
        self.host = self.fp.Host("local", "local", "-", self.fp.Spec(2, 2, 0, 2), 0.0, time.time(), state="ready")

    def matrix(self, name):
        m = self.fp.Matrix(str(self.path[name]))
        m.resolve()
        return m

    def run_of(self, ms, verify=2, fresh=False):
        """The run of `ms` as Run.run starts it: its matrices' state dirs
        made, the rows of earlier runs copied in (with `fresh`, of its own
        matrices alone), and what waits on a row it has queued."""
        args = mock.Mock(local=True, s3_region=None, s3_bucket=None, verify=verify, fresh=fresh)
        with contextlib.redirect_stdout(io.StringIO()):
            run = self.fp.Run(ms, args)
            for m in ms:
                m.state.mkdir(parents=True, exist_ok=True)
            run.share_rows()
            for jid in [j for j in run.waiting if j in run.rows]:
                run.release(jid)
        return run

    @staticmethod
    def todo(run, copy=""):
        return [i for i in run.queue if i.copy == copy and i.wid not in run.done]

    def lines(self, name):
        return self.fp.read_jsonl(self.fp.FARM / name / self.fp.INDEX)

    def finish(self, run, items, seq):
        """Stores a row for each of `items` in flush `seq` of the host, its
        frames from its seed (a derived job's from its own), and lands it."""
        for item in items:
            env = run.env_of(item.job)
            frames = int(env["STRIMS_SIM_SEED"]) * 10 + (env["STRIMS_SIM_X"] == "b")
            run.store(self.host, item, {"row": {"trace": f"t{frames}", "frames": frames}, "wall_s": 2.0 + frames,
                                        "cpu_s": 1.0 + frames, "max_rss_mb": 100 + frames, "flush": seq})
        run.land(self.host, seq, {"reads": True})
        run.flush_rows()

    def test_a_run_begins_on_a_whole_second_as_the_ledger_stamps_them(self):
        run = self.run_of(self.ms)
        self.assertEqual((run.began.microsecond, run.began.utcoffset()), (0, datetime.timedelta(0)))

    def test_one_run_of_a_key_gives_every_job_of_it_its_own_line(self):
        jobs = {m.name: m.jobs() for m in self.ms}
        every = [j for js in jobs.values() for j in js]
        self.assertEqual((len(every), len({j.id for j in every}), len({j.key for j in every})), (18, 18, 6))
        run = self.run_of(self.ms)
        old = {j.id: j for j in jobs["k-00"] if j.arm == "old"}
        # The first matrix's first arm's jobs run, each for its key's jobs.
        self.assertEqual({i.job.id for i in run.items.values() if not i.copy}, set(old))
        self.assertEqual(set(run.owners), set(old))
        fields = list(dict.fromkeys(self.ms[0].row_fields() + self.ms[1].row_fields()))
        for jid, own in run.owners.items():
            self.assertEqual([(m.name, j.arm) for m, j in own], [("k-00", "old"), ("k-00", "new"), ("k-01", "other")])
            self.assertEqual({j.key for _, j in own}, {old[jid].key})
            self.assertEqual({run.lead[j.id] for _, j in own}, {jid})
            # Its line keeps both matrices' fields.
            self.assertEqual(run.fields[jid], fields)
        self.assertEqual(run.bins, [self.ms[0].bin_name(self.ms[0].sources["old"])])
        # A derived job waits on the job that runs its source's key.
        plain = {j.id for j in old.values() if not j.after}
        derived = [j for j in old.values() if j.after]
        self.assertEqual({i.job.id for i in self.todo(run)}, plain)
        self.assertEqual(set(run.waiting), plain)
        self.assertEqual({w.job.after for ws in run.waiting.values() for w in ws}, plain)
        # The verify copies: each matrix's first jobs by id, of two keys.
        verify = {i.job.id for i in run.items.values() if i.copy == "v"}
        for m in self.ms:
            first = list(dict.fromkeys(run.lead[j.id] for j in sorted(jobs[m.name], key=lambda j: j.id)))
            self.assertLessEqual(set(first[:2]), verify, m.name)
        self.assertLessEqual(len(verify), 4)

        self.finish(run, self.todo(run), 0)
        # What a derived job takes is its item's, and so its owners' too.
        self.assertEqual({i.job.id for i in self.todo(run)}, {j.id for j in derived})
        for j in derived:
            seed = int(dict(j.env)["STRIMS_SIM_SEED"])
            self.assertEqual(run.derived[j.id], {"STRIMS_SIM_Y": str(seed * 10)})
            for _, o in run.owners[j.id]:
                self.assertEqual(run.env_of(o)["STRIMS_SIM_Y"], str(seed * 10))
        self.finish(run, self.todo(run), 1)
        self.assertEqual((self.todo(run), run.waiting), ([], {}))

        lines = {n: self.lines(n) for n in ("k-00", "k-01")}
        self.assertEqual([len(v) for v in lines.values()], [12, 6])
        self.assertEqual({r["id"] for v in lines.values() for r in v}, {j.id for j in every})
        by_key = collections.defaultdict(list)
        for n, v in lines.items():
            for r in v:
                by_key[r["key"]].append((n, r))
        self.assertEqual(len(by_key), 6)
        same = ("binary", "env", "host", "wall_s", "cpu_s", "max_rss_mb", "src", "data", "reads", "row")
        for key, got in by_key.items():
            self.assertEqual([(n, r["arm"], r.get("from")) for n, r in got],
                             [("k-00", "old", None), ("k-00", "new", "k-00"), ("k-01", "other", "k-00")])
            self.assertEqual(len({json.dumps([r[f] for f in same]) for _, r in got}), 1, key)
            for _, r in got:
                self.assertEqual(r["commit"], self.commits[r["arm"]])
                if r["env"]["STRIMS_SIM_X"] == "b":
                    self.assertEqual(r["env"]["STRIMS_SIM_Y"], str(int(r["env"]["STRIMS_SIM_SEED"]) * 10))
        # The run ran each key once, and walls count it once.
        self.assertEqual(run.ran, 6)
        self.assertEqual(len(self.fp.index_walls()), 6)

    def test_a_rerun_takes_each_jobs_line_and_verifies_by_job(self):
        first = self.run_of(self.ms)
        self.finish(first, self.todo(first), 0)
        self.finish(first, self.todo(first), 1)
        # Every job has a line of its own and none of a verify copy, though
        # a key has three lines: each verify copy runs.
        run = self.run_of(self.ms)
        verify = self.todo(run, "v")
        self.assertTrue(verify)
        self.assertEqual({i.wid for i in run.items.values() if i.wid not in run.done}, {i.wid for i in verify})
        self.assertEqual(set(run.prior), set(run.owners))
        for m in self.ms:
            self.assertEqual(len(self.lines(m.name)), len(m.jobs()), m.name)
        self.finish(run, verify, 2)
        self.assertEqual((run.verified, run.mismatches), (len(verify), 0))
        for n, owners in (("k-00", 2), ("k-01", 1)):
            copies = [r for r in self.lines(n) if r["copy"] == "v"]
            self.assertEqual(len(copies), len(verify) * owners, n)
        again = self.run_of(self.ms)
        self.assertEqual(again.done, set(again.items))
        # A matrix new to the farm takes a line of each of its jobs, of its
        # own id, arm and commit, from a matrix that ran its key.
        m2 = self.matrix("k-02")
        late = self.run_of([m2])
        self.assertEqual({i.copy for i in late.items.values() if i.wid not in late.done}, {"v"})
        got = self.lines("k-02")
        self.assertEqual(sorted((r["id"], r["arm"], r["commit"]) for r in got),
                         sorted((j.id, j.arm, j.commit) for j in m2.jobs()))
        self.assertEqual({r.get("from") for r in got}, {"k-00"})

    def test_a_fresh_run_takes_no_other_runs_line(self):
        # A matrix new to the farm takes each job's line from the matrix
        # that ran its key, and names each line it takes (estimate's
        # `taken`); with --fresh it takes none and runs every job. A fresh
        # rerun of matrices that ran takes their own lines.
        first = self.run_of(self.ms)
        self.finish(first, self.todo(first), 0)
        self.finish(first, self.todo(first), 1)
        m2 = self.matrix("k-02")
        ran = {(n, r["id"]): r for n in ("k-00", "k-01") for r in self.lines(n) if not r["copy"]}
        fresh = self.run_of([m2], verify=0, fresh=True)
        self.assertEqual((fresh.rows, fresh.taken, fresh.done), ({}, {}, set()))
        self.assertEqual(self.lines("k-02"), [])
        late = self.run_of([m2], verify=0)
        self.assertEqual(set(late.taken), {j.id for j in m2.jobs()})
        for j in m2.jobs():
            line = late.taken[j.id]
            self.assertEqual(line["key"], j.key)
            self.assertEqual(line, {"matrix": line["matrix"],
                                    **{k: ran[(line["matrix"], line["id"])].get(k) for k in self.fp.TAKEN_FIELDS}})
        again = self.run_of(self.ms, verify=0, fresh=True)
        self.assertEqual(again.done, set(again.items))
        self.assertTrue(again.taken)
        self.assertLessEqual({line["matrix"] for line in again.taken.values()}, {"k-00", "k-01"})

    def test_a_verify_copy_whose_trace_differs_is_a_mismatch(self):
        first = self.run_of(self.ms)
        self.finish(first, self.todo(first), 0)
        self.finish(first, self.todo(first), 1)
        run = self.run_of(self.ms)
        verify = self.todo(run, "v")
        self.assertTrue(verify)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            for item in verify:
                run.store(self.host, item, {"row": {"trace": "t-other", "reads_hash": "r2"}, "wall_s": 1.0,
                                            "flush": 2})
        self.assertEqual((run.verified, run.mismatches), (0, len(verify)))
        said = [line for line in out.getvalue().splitlines() if "MISMATCH" in line]
        self.assertEqual(len(said), len(verify))
        for line, item in zip(said, verify):
            self.assertIn(f"MISMATCH: job {item.job.id} ", line)
            self.assertIn(f"trace {run.rows[item.job.id]['row']['trace']} reads None on local, trace t-other reads r2 "
                          "on local", line)
        got = self.fp.read_jsonl(self.fp.FARM / "k-00" / "mismatches.jsonl")
        self.assertEqual({r["again"]["row"]["trace"] for r in got}, {"t-other"})

    def test_a_job_whose_binary_isnt_built_runs_as_its_own(self):
        # An estimate's: its key is unknown.
        for b in self.bins[1:]:
            (self.fp.BIN / b).unlink()
        ms = [self.matrix("k-00"), self.matrix("k-01")]
        self.assertEqual(len([j for m in ms for j in m.jobs() if j.key]), 6)
        run = self.run_of(ms, verify=0)
        self.assertEqual(len(run.items), 18)
        self.assertTrue(all(len(own) == 1 for own in run.owners.values()))


class StepScale(unittest.TestCase):
    """A row of strims-sim's 1 ms step times a job of the 250 µs one at its
    wall times step_factor's of its wall per simulated minute, and a 250 µs
    row a 1 ms job over it, until a test and environment has STEP_NEW_ROWS
    rows of the job's step; past_ratios leaves out the runs whose model
    scaled rows timed for the most part."""

    AFTER = "2026-12-01T00:00:00+00:00"

    def setUp(self):
        # Commits that contain the 250 µs default and that don't: "fork"
        # forked before it and ran after it.
        p = mock.patch.object(fp, "_contains_default", {"old": False, "fork": False, "new": True})
        p.start()
        self.addCleanup(p.stop)

    @staticmethod
    def row(i, wall, commit, env=None, at=None):
        return {"test": "t", "env": {"STRIMS_SIM_SEED": str(i), **(env or {"X": "a"})}, "wall_s": wall,
                "at": at or f"2026-12-{i:02d}", "type": "c7a.8xlarge", "commit": commit}

    def test_factor_by_minute_wall(self):
        for w, want in ((0.2, 2.4), (0.6, 2.4), (3.4, 1.7), (10.0, 1.3), (600.0, 1.3)):
            self.assertAlmostEqual(fp.step_factor(w), want)
        f = [fp.step_factor(w) for w in (0.6, 1.5, 3.4, 6.0, 10.0)]
        self.assertEqual(f, sorted(f, reverse=True))
        self.assertAlmostEqual(fp.step_factor((0.6 * 3.4) ** 0.5), (2.4 + 1.7) / 2)
        # A cell four times as long takes four times the wall, at one
        # wall a simulated minute: calibration_star's 15 s besides its
        # CAL_SECS, a sweep's besides STREAM_SECS.
        self.assertAlmostEqual(fp.minute_wall(30.0, {"STRIMS_SIM_CAL_SECS": "45"}), 30.0)
        self.assertAlmostEqual(fp.minute_wall(120.0, {"STRIMS_SIM_CAL_SECS": "225"}), 30.0)
        self.assertAlmostEqual(fp.minute_wall(5.0, {"STRIMS_SIM_STREAM_SECS": "105"}), 2.5)
        self.assertEqual(fp.minute_wall(7.0, {}), 7.0)
        self.assertEqual(fp.minute_wall(7.0, {"STRIMS_SIM_CAL_SECS": "x"}), 7.0)

    def test_step_of_rows_and_jobs(self):
        cases = (
            ({}, "new", "2026-11-20"),            # before the default, of any commit
            ({}, "fork", self.AFTER),             # a branch forked before it, run after
            ({"STRIMS_SIM_TICK_US": "1000"}, "new", self.AFTER),
        )
        for env, commit, at in cases:
            self.assertEqual(fp.step_us(env, commit, at), 1000, (env, commit, at))
        self.assertEqual(fp.step_us({}, "new", self.AFTER), 250)
        self.assertEqual(fp.step_us({"STRIMS_SIM_TICK_US": "250"}, "old", "2026-11-20"), 250)
        self.assertIsNone(fp.step_us({"STRIMS_SIM_TICK_US": "x"}, "new", self.AFTER))
        # A job: its env's step, else its commit's.
        self.assertEqual((fp.step_us({}, "old"), fp.step_us({}, "new")), (1000, 250))
        self.assertEqual(fp.step_us({"STRIMS_SIM_TICK_US": "500"}, "new"), 500)

    def test_git_failure_falls_back_to_the_time(self):
        for fail in (mock.Mock(side_effect=OSError), mock.Mock(return_value=SimpleNamespace(returncode=128))):
            with mock.patch.object(fp, "_contains_default", {}), mock.patch.object(fp.subprocess, "run", fail):
                self.assertIsNone(fp.has_default_step("abc"))
                self.assertEqual(fp.step_us({}, "abc", "2026-11-20"), 1000)
                self.assertEqual(fp.step_us({}, "abc", self.AFTER), 250)
                self.assertEqual(fp.step_us({}, "abc"), 250)
                self.assertEqual(fail.call_count, 1)  # cached

    def test_priors_scale_other_step_rows_then_take_own(self):
        job = SimpleNamespace(id="j", test="t", env=(("STRIMS_SIM_SEED", "1"), ("X", "a")), commit="new")
        owners = {"j": [(None, job)]}
        recs = [self.row(i, 40.0, "old") for i in range(1, 3)] + [self.row(3, 40.0, "fork")]
        recs += [self.row(i, 50.0, "new") for i in range(4, 6)]
        walls, old = fp.priors(owners, recs, {})
        self.assertAlmostEqual(walls["j"], (3 * 40.0 * 1.3 + 2 * 50.0) / 5)
        self.assertAlmostEqual(old["j"], 0.6)
        recs += [self.row(i, 60.0, "new") for i in range(6, 6 + fp.STEP_NEW_ROWS - 2)]
        walls, old = fp.priors(owners, recs, {})
        self.assertAlmostEqual(walls["j"], (2 * 50.0 + (fp.STEP_NEW_ROWS - 2) * 60.0) / fp.STEP_NEW_ROWS)
        self.assertEqual(old["j"], 0.0)

    def test_priors_of_a_job_on_an_old_base(self):
        # A 1 ms job: its step's rows as they are, 250 µs rows over the
        # factor.
        recs = [self.row(i, 40.0, "old") for i in range(1, 4)] + [self.row(i, 52.0, "new") for i in range(4, 6)]
        job = SimpleNamespace(id="j", test="t", env=(("STRIMS_SIM_SEED", "1"), ("X", "a")), commit="old")
        walls, old = fp.priors({"j": [(None, job)]}, recs, {})
        self.assertAlmostEqual(walls["j"], (3 * 40.0 + 2 * 52.0 / 1.3) / 5)
        self.assertAlmostEqual(old["j"], 0.4)

    def test_cell_fallback_by_environment(self):
        m = type("M", (), dict(axes={"X": ["a", "b", "c"], "STRIMS_SIM_TICK_US": ["100", "250"]}, derives=[],
                               env={"Y": "1"}, arm_env={"main": {}}, tests={"t"}))()  # hashable, as a Matrix is
        job = SimpleNamespace(id="j", arm="main", test="t", env=(("STRIMS_SIM_SEED", "1"), ("X", "c"), ("Y", "1")),
                              commit="new")
        a, b = {"X": "a", "Y": "1"}, {"X": "b", "Y": "1"}
        # X=a has STEP_NEW_ROWS of the job's step, and they alone count
        # of it; X=b has only 1 ms rows, scaled; a 100 µs step's are left
        # out.
        recs = [self.row(i, 10.0, "new", a) for i in range(1, 1 + fp.STEP_NEW_ROWS)]
        recs += [self.row(20 + i, 10.0, "old", a) for i in range(2)]
        recs += [self.row(23 + i, 20.0, "old", b) for i in range(2)]
        recs += [self.row(26, 99.0, "new", b | {"STRIMS_SIM_TICK_US": "100"})]
        walls, old = fp.priors({"j": [(m, job)]}, recs, {})
        n = fp.STEP_NEW_ROWS + 2
        self.assertAlmostEqual(walls["j"], (fp.STEP_NEW_ROWS * 10.0 + 2 * 20.0 * 1.3) / n)
        self.assertAlmostEqual(old["j"], 2 / n)

    def test_estimate_old_step_share(self):
        items = [SimpleNamespace(wid=w, job=SimpleNamespace(id=w)) for w in "abc"]
        expect = {"a": 100.0, "b": 300.0, "c": 600.0}
        run = SimpleNamespace(
            testbed=None, queue=items, done=set(), waiting={}, items={}, bins=[], duckdb="duckdb", regions={},
            pools=[], args=SimpleNamespace(work_per_boot=2, max_vcpus=None, s3_region="r1"), boot_s=lambda: 60.0,
            live_vcpus=lambda n: 0, expected=lambda i: expect[i.job.id], work_left=lambda: 1000.0,
            prior=dict(expect), prior_old={"a": 1.0, "b": 0.5}, owners={}, taken={},
        )
        with mock.patch.object(fp, "plan_fleet", return_value=[]), \
                mock.patch.object(fp, "past_ratios", return_value=(1.0, 1.0, 0)), \
                mock.patch.object(fp, "past_stored_per_job", return_value=0):
            est = fp.Run.estimate(run)
        self.assertEqual(est["old_step_share"], round((100 * 1.0 + 300 * 0.5) / 1000, 2))
        run.queue, run.prior_old = [], {}
        with mock.patch.object(fp, "plan_fleet", return_value=[]), \
                mock.patch.object(fp, "past_ratios", return_value=(1.0, 1.0, 0)), \
                mock.patch.object(fp, "past_stored_per_job", return_value=0):
            self.assertEqual(fp.Run.estimate(run)["old_step_share"], 0.0)

    def run_costs(self, runs):
        costs = Path(tempfile.mkdtemp(prefix="simlab-farm-step-")) / "costs.jsonl"
        self.addCleanup(shutil.rmtree, costs.parent)
        fp.append_jsonl(costs, runs)
        return mock.patch.object(fp, "COSTS", costs)

    @staticmethod
    def cost_run(kind, began, ratio, share=None, jobs=10):
        est = {"jobs": 10, "model_wall_s": 100, "model_cost": 1.0, "wall_s": 100, "cost": 1.0}
        est |= {} if share is None else {"old_step_share": share}
        return {"kind": kind, "began": began, "jobs": jobs, "wall_s": 100 * ratio, "cost": ratio, "estimate": est}

    def test_past_ratios_leave_out_old_step_models(self):
        before, after, run = "2026-11-23T10:00:00+00:00", "2026-11-25T10:00:00+00:00", self.cost_run
        with self.run_costs([
            run("test", before, 1.5),        # one step's code and rows
            run("test", after, 3.0),         # 1 ms rows unscaled
            run("test", after, 2.5, 0.9),    # mostly scaled rows
            run("test", after, 1.7, 0.2),
            run("testbed", after, 1.2),
        ]):
            for kind, want in (("test", (1.6, 1.6, 2)), ("testbed", (1.2, 1.2, 1))):
                for got, w in zip(fp.past_ratios(kind), want):
                    self.assertAlmostEqual(got, w)
        with self.run_costs([run("test", after, 3.0), run("test", after, 2.5, 0.9)]):
            self.assertEqual(fp.past_ratios("test"), (1.0, 1.0, 0))

    def test_past_ratios_leave_out_runs_that_stored_no_row(self):
        """A run whose jobs all failed (fast: a broken image) ran none of the
        work its model times, and doesn't take a place among the last 5 from
        a run that did."""
        at, run = "2026-11-25T10:00:00+00:00", self.cost_run
        working = [run("testbed", at, x) for x in (1.6, 1.8, 2.0, 1.7, 1.9)]
        failed = [run("testbed", at, 0.3, jobs=0) for _ in range(3)]
        with self.run_costs(working[:2] + failed + working[2:4] + failed[:1] + working[4:]):
            for got, w in zip(fp.past_ratios("testbed"), (1.8, 1.8, 5)):
                self.assertAlmostEqual(got, w)
        with self.run_costs(failed):
            self.assertEqual(fp.past_ratios("testbed"), (1.0, 1.0, 0))
        # A run that stored half its jobs' rows still counts; under half,
        # as one that stored 980 of 6072, doesn't.
        with self.run_costs([run("testbed", at, 1.5, jobs=5)]):
            self.assertEqual(fp.past_ratios("testbed")[2], 1)
        few = run("testbed", at, 0.2, jobs=980)
        few["estimate"]["jobs"] = 6072
        with self.run_costs([run("testbed", at, 1.5, jobs=4), few]):
            self.assertEqual(fp.past_ratios("testbed"), (1.0, 1.0, 0))


# A test matrix but for its [arms], more of [env], and what follows [axes].
ARMED = """\
package = "strims-sim"
target = "scenarios"
test = ["t1", "t2"]
[arms]
{arms}
[env]
STRIMS_SIM_JOB = "1"
STRIMS_SIM_TICK_US = "250"
{env}
[axes]
STRIMS_SIM_SEED = ["1", "2"]
X = ["a", "b"]
{more}"""


class ArmSettings(unittest.TestCase):
    """An arm is a git ref or a table {ref, env}, its env read as [env] is:
    its jobs take [env], the arm's settings over that and the axes over
    both, and are the jobs, ids and keys, of a matrix with those settings
    in [env], which the priors time alike; a table's other keys, no ref,
    settings an axis or [[derive]]'s set names, a [[derive]] from naming
    what a job it selects lacks, and a testbed matrix's table are errors."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-arms-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        # Keys hash a binary's sha256: a stand-in's, not one of the farm's.
        p = mock.patch.object(fp, "bin_hash", lambda name: "h")
        p.start()
        self.addCleanup(p.stop)

    def matrix(self, arms, env="", more="", name="m", sub="", text=None):
        path = self.dir / sub / f"{name}.toml"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text if text is not None else ARMED.format(arms=arms, env=env, more=more))
        m = fp.Matrix(str(path))
        m.resolve()
        return m

    def refused(self, arms, more="", text=None):
        """The error the matrix, or else its jobs, exit with."""
        with self.assertRaises(SystemExit) as e:
            self.matrix(arms, more=more, name="bad", text=text).jobs()
        msg = str(e.exception)
        self.assertIn(str(self.dir / "bad.toml"), msg)
        return msg

    @staticmethod
    def jobs(m, arm=None):
        return [(j.id, j.key, j.commit, j.test, j.env, j.after, j.derive) for j in m.jobs()
                if arm is None or j.arm == arm]

    def test_an_arm_is_a_ref_or_a_table_of_its_ref_and_settings(self):
        m = self.matrix('base = "HEAD"\ntold = { ref = "HEAD", env = { K = "on" } }\n'
                        'bare = { ref = "HEAD" }\nempty = { ref = "HEAD", env = {} }')
        self.assertEqual(m.arms, {"base": "HEAD", "told": "HEAD", "bare": "HEAD", "empty": "HEAD"})
        self.assertEqual(m.arm_env, {"base": {}, "told": {"K": "on"}, "bare": {}, "empty": {}})
        self.assertEqual(len(set(m.commits.values())), 1)
        # A table without settings is its ref alone: the same jobs.
        self.assertEqual(self.jobs(m, "bare"), self.jobs(m, "base"))
        self.assertEqual(self.jobs(m, "empty"), self.jobs(m, "base"))
        self.assertEqual({j[0] for j in self.jobs(m, "told")} & {j[0] for j in self.jobs(m, "base")}, set())
        self.assertEqual(len(m.jobs()), 4 * 2 * 4)

    def test_an_arms_settings_layer_over_env_and_under_the_axes(self):
        m = self.matrix('told = { ref = "HEAD", env = { B = "arm", C = "arm" } }\nbase = "HEAD"',
                        env='A = "env"\nB = "env"\nX = "env"')
        envs = {(j.arm, j.test, dict(j.env)["STRIMS_SIM_SEED"], dict(j.env)["X"]): dict(j.env) for j in m.jobs()}
        common = {"STRIMS_SIM_JOB": "1", "STRIMS_SIM_TICK_US": "250", "STRIMS_SIM_SEED": "2", "X": "b"}
        self.assertEqual(envs[("base", "t1", "2", "b")], {**common, "A": "env", "B": "env"})
        self.assertEqual(envs[("told", "t1", "2", "b")], {**common, "A": "env", "B": "arm", "C": "arm"})
        # The canary, of the first job, told's, takes its overrides over
        # the arm's settings.
        m.canary = {"C": "canary"}
        canary = m.canary_job()
        self.assertEqual(canary.arm, "told")
        self.assertEqual(dict(canary.env), {**common, "STRIMS_SIM_SEED": "1", "X": "a", "A": "env", "B": "arm",
                                            "C": "canary"})

    def test_a_derive_may_select_and_wait_by_an_arms_settings(self):
        m = self.matrix('base = "HEAD"\ntold = { ref = "HEAD", env = { C = "on" } }', more=(
            '[[derive]]\nwhen = { C = "on", X = "b" }\nfrom = { X = "a" }\nset = { Y = "frames" }\n'))
        by = {(j.arm, j.test, dict(j.env)["STRIMS_SIM_SEED"], dict(j.env)["X"]): j for j in m.jobs()}
        derived = by[("told", "t1", "1", "b")]
        self.assertEqual((derived.after, derived.derive), (by[("told", "t1", "1", "a")].id, (("Y", "frames"),)))
        # when names C, which base doesn't set: it selects told's jobs alone.
        self.assertEqual([j.arm for j in m.jobs() if j.after], ["told"] * 4)

    def test_a_derives_from_names_only_what_the_jobs_it_selects_have(self):
        derive = '[[derive]]\nwhen = { X = ["b"] }\nfrom = { X = "a", C = "off" }\nset = { Y = "frames" }\n'
        msg = self.refused('base = "HEAD"\ntold = { ref = "HEAD", env = { C = "on" } }', more=derive)
        self.assertIn("[[derive]] 1: from names ['C'], which arm base's jobs it selects don't have", msg)
        # base's [env]-form twin, a matrix of base alone, is refused too.
        msg = self.refused('base = "HEAD"', more=derive)
        self.assertIn("[[derive]] 1: when and from name ['C']", msg)
        # Where every arm's jobs have C, from [env] or from each arm's
        # settings, the jobs are those of the arms' [env]-form twins (the
        # C=off jobs waited on, one per test and seed at the one commit,
        # are shared).
        cases = (
            ('base = "HEAD"\ntold = { ref = "HEAD", env = { C = "on" } }', 'C = "env"', {"base": "env", "told": "on"}),
            ('lo = { ref = "HEAD", env = { C = "lo" } }\nhi = { ref = "HEAD", env = { C = "hi" } }', "",
             {"lo": "lo", "hi": "hi"}),
        )
        for arms, env, twins in cases:
            with self.subTest(arms=arms):
                m = self.matrix(arms, env=env, more=derive, sub="table")
                self.assertEqual(sum(bool(j.after) for j in m.jobs()), 2 * 2 * 2)
                want = set()
                for arm, c in twins.items():
                    want |= set(self.jobs(self.matrix(f'{arm} = "HEAD"', env=f'C = "{c}"', more=derive,
                                                      sub=f"env-{arm}")))
                self.assertEqual(len(self.jobs(m)), len(want))
                self.assertEqual(set(self.jobs(m)), want)

    def test_an_arms_env_reads_as_env_does(self):
        table = self.matrix('told = { ref = "HEAD", env = { K = 1, F = 0.5 } }', sub="table")
        plain = self.matrix('told = "HEAD"', env='K = 1\nF = 0.5', sub="env")
        self.assertEqual(table.arm_env, {"told": {"K": "1", "F": "0.5"}})
        self.assertEqual(self.jobs(table), self.jobs(plain))
        self.assertTrue(all(j[1] for j in self.jobs(table)))

    def test_what_an_arm_may_not_be(self):
        cases = (
            ('told = { ref = "HEAD", envs = { K = "on" } }', "an arm's table takes ref and env, not envs"),
            ('told = { env = { K = "on" } }', "an arm's table needs ref"),
            ('told = { ref = 3 }', "an arm's table needs ref"),
            ('told = { ref = "HEAD", env = "K=on" }', "env is a table, as [env] is"),
            ('told = { ref = "HEAD", env = { X = "c", K = "on" } }', "env sets ['X'], which [axes] set"),
        )
        for arms, want in cases:
            with self.subTest(arms=arms):
                msg = self.refused(arms)
                self.assertIn("[arms] told: ", msg)
                self.assertIn(want, msg)
        msg = self.refused('told = { ref = "HEAD", env = { C = "on" } }', more=(
            '[[derive]]\nwhen = { X = "b" }\nfrom = { X = "a" }\nset = { C = "frames" }\n'))
        self.assertIn("[[derive]] 1: set names ['C'], which [env], [axes] or an arm's env set", msg)
        tb = TESTBED_MATRIX.format(commit="HEAD").replace('main = "HEAD"', 'main = { ref = "HEAD" }')
        msg = self.refused("", text=tb)
        self.assertIn("[arms] main: a testbed matrix's arm is a git ref alone", msg)

    def test_an_arm_with_settings_is_the_job_with_them_in_env(self):
        derive = '[[derive]]\nwhen = { X = "b" }\nfrom = { X = "a" }\nset = { Y = "frames" }\n'
        arm = 'told = { ref = "HEAD", env = { K = "on", J = "arm" } }'
        table = self.matrix(arm, env='J = "env"', more=derive, name="armenv", sub="table")
        plain = self.matrix('told = "HEAD"', env='J = "arm"\nK = "on"', more=derive, name="armenv", sub="env")
        self.assertEqual(table.arms, plain.arms)
        self.assertEqual(table.arm_env, {"told": {"K": "on", "J": "arm"}})
        self.assertEqual(self.jobs(table), self.jobs(plain))
        self.assertTrue(all(j[1] for j in self.jobs(table)))
        self.assertEqual(table.canary_job(), plain.canary_job())
        other = self.matrix('base = "HEAD"', name="other")
        self.assertEqual(fp.run_name([table]), fp.run_name([plain]))
        self.assertEqual(fp.run_name([table, other]), fp.run_name([other, plain]))
        # Arms with and without settings in one matrix: each arm's jobs are
        # those of a matrix of its own form.
        both = self.matrix(f'base = "HEAD"\n{arm}', env='J = "env"', more=derive, name="both")
        alone = self.matrix('base = "HEAD"', env='J = "env"', more=derive, name="alone")
        self.assertEqual(self.jobs(both, "told"), self.jobs(plain))
        self.assertEqual(self.jobs(both, "base"), self.jobs(alone))

    def test_priors_time_an_arm_with_settings_as_its_env_form(self):
        """The cell fallback matches rows against [env] under the job's
        arm's settings: a K=on arm by the K=on rows, as a matrix with K=on
        in [env] does, and the arm without settings by the rows without."""
        table = self.matrix('base = "HEAD"\ntold = { ref = "HEAD", env = { K = "on" } }', sub="table")
        plain = self.matrix('told = "HEAD"', env='K = "on"', sub="env")
        base = {"STRIMS_SIM_JOB": "1", "STRIMS_SIM_TICK_US": "250", "STRIMS_SIM_SEED": "9", "X": "c"}
        recs = [{"test": t, "env": {**base, **e}, "wall_s": w, "at": f"2026-12-0{i}", "type": "c7a.8xlarge",
                 "commit": "c"} for t in ("t1", "t2") for e, w in (({"K": "on"}, 30.0), ({}, 10.0))
                for i in (1, 2)]

        def walls(m):
            got, _ = fp.priors({j.id: [(m, j)] for j in m.jobs()}, recs, {})
            return {(j.arm, j.test, j.env): got[j.id] for j in m.jobs()}

        t, p = walls(table), walls(plain)
        self.assertEqual({k: v for k, v in t.items() if k[0] == "told"}, p)
        self.assertEqual(set(p.values()), {30.0})
        self.assertEqual({v for k, v in t.items() if k[0] == "base"}, {10.0})


class S3Ledger(unittest.TestCase):
    """farm.py's S3 ledger read by run: a run name's every use, or what a
    run used since its controller started (its costs.jsonl line's)."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-s3-")
        self.addCleanup(tmp.cleanup)
        self.ledger = Path(tmp.name) / "s3.jsonl"
        patch = mock.patch.object(fp, "S3_LEDGER", self.ledger)
        patch.start()
        self.addCleanup(patch.stop)

    @staticmethod
    def when(at):
        """2026-11-17 at `at` (HH:MM, or HH:MM:SS), UTC."""
        return datetime.datetime.fromisoformat(f"2026-11-17T{at}{':00' if len(at) == 5 else ''}+00:00")

    def line(self, at, source, posts, host=None, run="m1"):
        rec = {"run": run, "at": self.when(at).isoformat(timespec="seconds"), "source": source,
               "region": "us-west-1", "tier1": {"post": posts}, "tier2": {}, "up": {}, "down": {},
               "stored": posts * 100}
        if host is not None:
            rec["host"] = host
        fp.append_jsonl(self.ledger, [rec])

    def posts(self, since=None, run="m1"):
        use = fp.s3_total(run, since=None if since is None else self.when(since))
        return use.tier1["post"], use.stored

    def test_a_run_of_the_same_name_later_counts_only_its_own(self):
        # A first run: its controller's line, one host's running totals and
        # a pull after it; then the matrices run again, under the same name.
        self.line("02:00", "controller", 1)
        self.line("02:01", "host", 5, host="i-1")
        self.line("02:02", "host", 9, host="i-1")
        self.line("02:30", "pull", 2)
        self.line("21:00", "controller", 1)
        self.line("21:02", "host", 7, host="i-2")
        self.line("21:03", "host", 4, run="m2", host="i-3")
        self.assertEqual(self.posts(), (20, 2000))
        self.assertEqual(self.posts(since="20:59"), (8, 800))
        self.assertEqual(self.posts(since="20:59", run="m2"), (4, 400))

    def test_a_line_of_the_since_second_counts(self):
        # The ledger stamps whole seconds: a line of the second a run began
        # is its, one of the second before isn't.
        self.line("20:59:59", "controller", 1)
        self.line("21:00:00", "controller", 2)
        self.assertEqual(self.posts(since="21:00:00"), (2, 200))

    def test_an_adopted_host_counts_what_it_added_since(self):
        # A host the second controller adopted: its running total holds the
        # first's flushes, which the first's window counts: its largest
        # total before then (9, not its first or its last) is the first's.
        self.line("02:01", "host", 5, host="i-1")
        self.line("02:05", "host", 9, host="i-1")
        self.line("02:06", "host", 8, host="i-1")
        self.line("21:01", "host", 12, host="i-1")
        self.assertEqual(self.posts(), (12, 1200))
        self.assertEqual(self.posts(since="21:00"), (3, 300))
        self.assertEqual(self.posts(since="01:00"), (12, 1200))

    def test_a_runs_costs_line_holds_the_s3_since_it_began(self):
        # An earlier run of the name, then this controller's, which began at
        # 21:00:00 (a line of that second is its) with one host.
        self.line("02:00", "controller", 1)
        self.line("02:01", "host", 9, host="i-1")
        self.line("21:00:00", "controller", 2)
        self.line("21:02", "host", 7, host="i-2")
        costs = self.ledger.with_name("costs.jsonl")
        began = self.when("21:00:00")
        launched = began.timestamp() + 30
        host = fp.Host("i-2", "c7a.xlarge", "z1", fp.Spec(4, 4, 0, 4), 0.1, launched, state="ready", region="r1",
                       ready_at=launched + 40, busy_s=60.0)
        run = object.__new__(fp.Run)
        run.__dict__.update(local=False, hosts=[host], testbed=object(), name="m1", began=began, regions={"r1": None},
                            ran=1, peak_slots=1, args=mock.Mock(work_per_boot=2), estimated=None,
                            fetch_lock=threading.Lock(), fetch_spans=[(10.0, 20.0, 400), (15.0, 25.0, 500),
                                                                     (40.0, 42.0, 100)])
        with mock.patch.object(fp, "COSTS", costs), mock.patch.object(fp, "log", lambda msg: None):
            run.account(launched + 300, False)
        rec = json.loads(costs.read_text())
        self.assertEqual((rec["run"], rec["began"], rec["s3"]["tier1"], rec["s3"]["stored"]),
                         ("m1", "2026-11-17T21:00:00+00:00", {"post": 9}, 900))
        # A testbed run's line holds its fetches: their bytes over the 17 s
        # any was under way (10 to 25 s, 40 to 42 s).
        self.assertEqual((rec["fetches"], rec["fetch_bytes"], rec["fetch_active_s"]), (3, 1000, 17.0))

    def test_spend_counts_testbed_egress_and_unknown_bytes_apart(self):
        """spend's egress: a testbed run's fetched bytes from its costs.jsonl
        line, on the day it ended; a testbed run whose line has none, or
        with no line (its rows say testbed), unknown, never 0; a test run
        none."""
        farm = self.ledger.parent / "farm"
        start = datetime.datetime(2026, 11, 17, 21, 0).astimezone()
        for name, at in (("m-tb", "21:00"), ("m-old", "22:00")):
            (farm / name).mkdir(parents=True)
            (farm / name / "farm.log").write_text(
                f"[{at}:00] 2026-11-17\n[{at}:01] {name}: 2 jobs over 1 arms\n"
                f"[{at}:05] launched i-0{name[2:]}a: c7a.xlarge\n"
                f"[{at[:3]}10:00] 2 jobs in 10.0 min on 1 instances (1 slots at most): $0.50\n")
            fp.append_jsonl(farm / name / "rows.jsonl", [{"id": "j", "kind": "testbed"}])
        end = (start + datetime.timedelta(minutes=10)).astimezone(datetime.UTC)
        fp.append_jsonl(farm / "costs.jsonl", [
            {"run": "m-tb", "kind": "testbed", "at": end.isoformat(), "wall_s": 600, "cost": 0.5,
             "fetch_bytes": 2 * fp.GB, "fetch_active_s": 40},
            {"run": "old-tb", "kind": "testbed", "at": "2026-11-18T20:00:00+00:00", "wall_s": 600, "cost": 0.25},
            {"run": "sim", "kind": "test", "at": "2026-11-18T21:00:00+00:00", "wall_s": 600, "cost": 0.25}])
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fp.spend(farm, farm / "csv")
        lines = out.getvalue().splitlines()
        day = start.date()
        self.assertEqual(lines[0].split()[:5], ["day", "spend", "S3", "egress", "runs"])
        self.assertEqual(next(x for x in lines if x.startswith(str(day))).split()[3], "$0.18?")
        # A day of testbed runs whose bytes are all unknown: "?" alone.
        self.assertEqual(next(x for x in lines if x.startswith("2026-11-18")).split()[3], "?")
        self.assertIn("$0.18 of testbed egress (2.0 GB fetched by 1 runs; 2 testbed runs' bytes unknown, "
                      "uncounted (?); no free tier deducted)", out.getvalue())
        with (farm / "csv" / "runs.csv").open() as f:
            rows = {r["run"]: (r["egress_bytes"], r["egress_usd"]) for r in csv.DictReader(f)}
        self.assertEqual(rows, {"m-tb": (str(2 * fp.GB), "0.1800"), "m-old": ("", ""), "old-tb": ("", ""),
                                "sim": ("0", "0.0000")})

    def test_past_stored_per_job_skips_interrupted_runs(self):
        costs = self.ledger.with_name("costs.jsonl")
        fp.append_jsonl(costs, [{"run": "m1", "kind": "testbed", "jobs": 10, "s3": {"stored": 1000}},
                                {"run": "m2", "kind": "testbed", "jobs": 1, "interrupted": True,
                                 "s3": {"stored": 1000}}])
        with mock.patch.object(fp, "COSTS", costs):
            self.assertEqual(fp.past_stored_per_job("testbed"), 100)


class Contract(unittest.TestCase):
    """This checkout's farm.py estimate --json over a farm of its own: a
    git repository as its main checkout (GIT_DIR), a matrix there and a
    stand-in aws CLI."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-contract-")
        cls.dir = Path(cls.tmp.name)
        (cls.dir / "bin").mkdir()
        (cls.dir / "bin" / "aws").write_text(AWS)
        (cls.dir / "bin" / "aws").chmod(0o755)
        cls.matrix = cls.dir / "m-00.toml"
        cls.matrix.write_text(MATRIX)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("AWS_", "GIT_"))}
        cls.env = env | {"GIT_DIR": str(cls.dir / ".git"), "GIT_CONFIG_NOSYSTEM": "1", "HOME": str(cls.dir),
                         "PATH": f"{cls.dir / 'bin'}:{env['PATH']}"}
        for cmd in (["init", "-q"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty",
                                     "-m", "x"]):
            subprocess.run(["git", *cmd], cwd=cls.dir, env=cls.env, check=True)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def estimate(self, *flags):
        return subprocess.run([sys.executable, str(FARM_PY), "estimate", *flags, "--regions", "r1", str(self.matrix)],
                              capture_output=True, text=True, env=self.env, cwd=self.dir, timeout=120)

    @staticmethod
    def untimed(text):
        return re.sub(r"(?m)^\[\d\d:\d\d:\d\d\] ", "[T] ", text)

    def test_estimate_json(self):
        p = self.estimate("--json")
        self.assertEqual(p.returncode, 0, p.stderr)
        est = json.loads(p.stdout)
        self.assertEqual(set(est), KEYS)
        self.assertEqual((est["jobs"], est["instances"], est["slots_by_region"]), (5, 1, {"r1": 32}))
        self.assertEqual(p.stdout.count("\n"), 1)
        # The text goes to stderr: what estimate prints without --json.
        text = self.estimate()
        self.assertEqual(text.returncode, 0, text.stderr)
        self.assertEqual(self.untimed(p.stderr), self.untimed(text.stdout))
        self.assertIn("5 jobs to run (0 more have rows)", p.stderr)

    def test_status_and_stop_from_the_command_line(self):
        d = self.dir / "stand-in"
        d.mkdir()
        (d / "farm.py").write_text(STAND_IN_RUN)
        p = subprocess.Popen([sys.executable, str(d / "farm.py"), "run", "m-00"], stdout=subprocess.DEVNULL,
                             env=self.env | {"REAL_FARM_PY": str(FARM_PY), "STAND_IN_OUT": str(d),
                                             "STAND_IN_FARM": str(self.dir / "target" / "sim-farm")})
        self.addCleanup(lambda: p.poll() is None and p.kill())

        def farm(*args):
            return subprocess.run([sys.executable, str(FARM_PY), *args], capture_output=True, text=True,
                                  env=self.env, cwd=self.dir, timeout=60)

        got = wait_for(lambda: (s := farm("status", "--regions", "r1")).stdout.startswith("live runs:") and s)
        self.assertEqual(got.returncode, 0, got.stderr)
        self.assertRegex(got.stdout, rf"^live runs:\n  m-00  pid {p.pid}  started [^\n]+  from {FARM_PY.parents[2]}\n$")
        none = farm("stop", "nope")
        self.assertEqual((none.returncode, none.stdout), (1, "no live run is or includes nope\n"))
        s = farm("stop", str(self.matrix), "--regions", "r1")
        self.assertEqual(s.returncode, 0, s.stdout + s.stderr)
        self.assertTrue(s.stdout.endswith("m-00: exited\nno instance tagged m-00 is left\n"), s.stdout)
        self.assertEqual((p.wait(120), (d / "signals").read_text()), (130, "SIGINT\n"))
        self.assertEqual(farm("status", "--regions", "r1").stdout, "no live runs\n")

    def test_quote_reads_it(self):
        regs = farm.Regenerations(self.dir / "regenerate", farm_py=FARM_PY, python=sys.executable)
        # The config's regions or the aws CLI's one: here AWS_REGION's.
        with mock.patch.dict(os.environ, self.env | {"AWS_REGION": "r1"}, clear=True):
            q = farm.quote([self.matrix], regs)
        self.assertIsNone(q.error, q.text)
        self.assertEqual(set(q.estimate), KEYS)
        self.assertEqual(q.estimate["cost"], json.loads(self.estimate("--json").stdout)["cost"])
        self.assertRegex(q.text, r"^\[\d\d:\d\d:\d\d\] r1: budget 256 vCPUs")
        self.assertEqual(regs.get(q.id)["state"], "quoted")


# A stand-in testbed_tables: <out> <tables> [--knob K=V ...] writes one
# table, the viewers', series_meta.json and job.json, its env the knobs.
FAKE_TABLES = """\
#!/usr/bin/env python3
import json, sys
from pathlib import Path
out, dest = Path(sys.argv[1]), Path(sys.argv[2])
knobs = dict(sys.argv[i + 1].split("=", 1) for i in range(3, len(sys.argv), 2))
if (out / "fail").exists():
    sys.exit("no node lines")
dest.mkdir()
(dest / "viewers.csv").write_text("viewer,host\\n0,1\\n1,2\\n")
(dest / "viewers.schema.json").write_text('{"columns":[{"name":"viewer","type":"BIGINT"},'
                                         '{"name":"host","type":"BIGINT"}]}')
(dest / "series_meta.json").write_text('{"sim":"strims-sim","bin_ms":100}')
(dest / "job.json").write_text(json.dumps({"k": "tb-0123456789abcdef", "sim": "testbed",
                                           "test": "calibration_star",
                                           "env": {"STRIMS_SIM_CAL_VIEWERS": "2", **knobs},
                                           "row": {"trace": "tb-0123", "lag_p99_ms": 250}}))
"""

TESTBED_MATRIX = """\
kind = "testbed"
repeats = 2
host_cores = 4
cell = "star-3-10"
knobs = {{ STRIMS_SIM_ARRIVALS = "trickle" }}
[repeat_env]
JOINS = ["1:3 2:9 3:14", "1:5 2:6 3:18", "1:1 2:2 3:3"]
[artifacts]
NODE_BIN = "node"
TABLES_BIN = "tables"
[arms]
main = "{commit}"
[env]
SECS = "30"
"""


class TestbedTables(unittest.TestCase):
    """A testbed run's tables, from the worker's fold to the controller's
    line (the module docs)."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-testbed-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        if str(FARM_PY.parent) not in sys.path:
            sys.path.insert(0, str(FARM_PY.parent))
        spec = importlib.util.spec_from_file_location("sim_farm_worker_tb", FARM_PY.parent / "worker.py")
        self.worker = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.worker)

    def host_root(self):
        """A host's farm dir whose bundle `b.tar.gz` holds the stand-in."""
        root = self.dir / "farm"
        self.worker.dirs(root)
        arts = root / "trees" / "b" / "artifacts"
        arts.mkdir(parents=True)
        (arts / "TABLES_BIN").write_text(FAKE_TABLES)
        (arts / "TABLES_BIN").chmod(0o755)
        return root

    def test_a_bundle_is_named_by_what_farm_adds_and_refused_without_it(self):
        # A farm.py that adds another set of artifacts names its bundles
        # apart: it never takes one packed without them.
        fp = load_farm_py()
        m = mock.Mock(kind="testbed", commands=["cargo build"], artifacts={"NODE_BIN": "x"})
        name = fp.Matrix.bin_name(m, "src")
        with mock.patch.object(fp, "ADDED_ARTIFACTS", fp.ADDED_ARTIFACTS[:1]):
            self.assertNotEqual(fp.Matrix.bin_name(m, "src"), name)
        # A bundle whose run.sh would build a sampler, without it, fails its
        # job before it runs.
        tree = self.dir / "tree"
        (tree / "hack" / "testbed").mkdir(parents=True)
        (tree / "hack" / "testbed" / "run.sh").write_text(
            'tcsample=${TCSAMPLE_BIN:-$root/target/testbed/tcsample}\nlink_bin=${LINK_BIN:-}\n')
        (tree / "artifacts").mkdir()
        (tree / "artifacts" / "LINK_BIN").write_text("")
        self.assertEqual(self.worker.bundle_lacks(tree), ["TCSAMPLE_BIN"])
        with mock.patch.object(self.worker, "tree_of", return_value=tree):
            with self.assertRaisesRegex(OSError, "lacks TCSAMPLE_BIN"):
                self.worker.testbed_run(self.dir, {"bin": "b.tar.gz", "env": {}}, self.dir / "work")
        (tree / "artifacts" / "TCSAMPLE_BIN").write_text("")
        self.assertEqual(self.worker.bundle_lacks(tree), [])

    def test_a_runs_tables_fold_as_its_cells_run_and_flush(self):
        root = self.host_root()
        out = root / "work" / "j1" / "out"
        out.mkdir(parents=True)
        job = {"id": "j1", "kind": "testbed", "bin": "b.tar.gz", "matrix": "tb", "arm": "main", "repeat": 2,
               "cell": "star-3-10", "knobs": {"STRIMS_SIM_ARRIVALS": "trickle"}, "fields": [],
               "commit": "c" * 40, "binary_sha256": "b" * 64}
        dest, meta, why = self.worker.testbed_tables(root, job, out)
        self.assertIsNone(why)
        self.assertEqual(dest, out / "tables")
        self.assertEqual(meta["env"]["STRIMS_SIM_ARRIVALS"], "trickle")
        sink = self.dir / "sink"
        (root / "policy.json").write_text(json.dumps({"dir": str(sink)}))
        args = mock.Mock(run="r1", instance="i-1", policy=str(root / "policy.json"), rotate_mb=100.0, duckdb=None)
        with mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.dir / "sim-db")}):
            store = self.worker.Store(root, args)
            row = {"steal_pct": 0.5, "node_lines_min": 40, "wall_s": 60.0}
            full = self.worker.lake_row(meta["row"], row)
            self.assertEqual({k: full[k] for k in ("_steal_share", "_node_lines_min")}, {"_steal_share": 0.005,
                                                                                      "_node_lines_min": 40})
            self.assertNotIn("_wall_s", full)
            tables = {k: meta[k] for k in ("k", "sim", "test", "env")}
            store.add("j1", {**job, "tables": tables}, {"id": "j1", "row": row, "key": meta["k"]}, full, dest)
            deadline = time.monotonic() + 300
            while not (root / "done" / "j1.json").exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            # Folded, its generation open: the next testbed run needn't wait.
            self.assertFalse(store.busy())
            self.assertFalse(store.idle())
            store.close(60)
        done = json.loads((root / "done" / "j1.json").read_text())
        self.assertEqual((done["flush"], done["key"]), (0, "tb-0123456789abcdef"))
        flushed = sink / "r1" / "i-1" / "0"
        runs = self.worker.store().duck(
            f"SELECT k, sim, test, cell, arm, seed, env, row_json, commit, binary_sha256 "
            f"FROM read_parquet('{flushed / 'runs.parquet'}');")
        self.assertEqual([(r["k"], r["sim"], r["test"], r["cell"], r["arm"], r["seed"]) for r in runs],
                         [("tb-0123456789abcdef", "testbed", "calibration_star", "star-3-10", "main", 2)])
        # Its provenance, as a test job's: the arm's commit, the bundle's sha.
        self.assertEqual((runs[0]["commit"], runs[0]["binary_sha256"]), ("c" * 40, "b" * 64))
        self.assertEqual(json.loads(runs[0]["env"])["STRIMS_SIM_ARRIVALS"], "trickle")
        self.assertEqual(json.loads(runs[0]["row_json"]), {**full})
        self.assertTrue((flushed / "viewers.parquet").exists())

    def broken_store(self, fold, jobs, batch=None, again=(), later=(), testbed=()):
        """A store whose fold is `fold`, given `jobs` to fold, run until it
        breaks or every job has a done result, each of `again` taken once it
        has one and added again (the controller's retry: the same id), and
        `later` added once every one of `jobs` has one; each of `testbed` a
        testbed run whose tables fail (FAKE_TABLES refuses its out dir), for
        the real Store.fold. The store, and each job's done result (None for
        none)."""
        root = self.host_root()
        (root / "policy.json").write_text(json.dumps({"dir": str(self.dir / "sink")}))
        args = mock.Mock(run="r1", instance="i-1", policy=str(root / "policy.json"), rotate_mb=100.0, duckdb=None)
        real_sleep = time.sleep
        patches = [mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.dir / "sim-db")}),
                   mock.patch.object(self.worker.Store, "fold", autospec=True, side_effect=fold),
                   mock.patch.object(self.worker.time, "sleep", lambda s: real_sleep(0.01))]
        if batch:
            patches.append(mock.patch.object(self.worker, "FOLD_BATCH", batch))
        with contextlib.ExitStack() as stack:
            for p in patches:
                stack.enter_context(p)
            store = self.worker.Store(root, args)

            def add(j):
                out = root / "work" / j / "out"
                out.mkdir(parents=True, exist_ok=True)
                job = {"id": j, "kind": "testbed"}
                if j in testbed:
                    (out / "fail").touch()
                    job.update(bin="b.tar.gz", tables_pending=True)
                store.add(j, job, {"id": j, "row": {"steal_pct": 0}}, {}, out)

            with store.cv:
                # All of them in place before the folder takes a batch.
                for j in jobs:
                    add(j)
            again, later, jobs = list(again), list(later), list(jobs)
            deadline = time.monotonic() + 300
            while (store.broken is None
                   and (again or later or not all((root / "done" / f"{j}.json").exists() for j in jobs))
                   and time.monotonic() < deadline):
                for j in [j for j in again if (root / "done" / f"{j}.json").exists()]:
                    (root / "done" / f"{j}.json").unlink()
                    again.remove(j)
                    with store.cv:
                        add(j)
                if later and all((root / "done" / f"{j}.json").exists() for j in jobs):
                    with store.cv:
                        for j in later:
                            add(j)
                    jobs += later
                    later = []
                real_sleep(0.05)
            store.close(0.1)
            # The folder writes a failed job's done result before it breaks
            # the store (break_down): it has ended before the test looks.
            for t in store.workers:
                t.join(120)
            self.assertFalse(any(t.is_alive() for t in store.workers))
        done = {j: json.loads(f.read_text()) if (f := root / "done" / f"{j}.json").exists() else None for j in jobs}
        return root, store, done

    def test_a_store_whose_folds_keep_failing_breaks_and_gives_back_what_waits(self):
        calls = []

        def fold(store, wids):
            calls.append(list(wids))
            raise RuntimeError("disk full")

        # One job a batch: j7 and j8 fail alone (counted), and with two
        # different jobs failed and nothing folded the store breaks; j9
        # behind them goes back.
        root, store, done = self.broken_store(fold, ["j9", "j8", "j7"], batch=1)
        self.assertEqual(calls, [["j7"]] * self.worker.FOLD_TRIES + [["j8"]] * self.worker.FOLD_TRIES)
        self.assertFalse(store.workers[0].is_alive())
        self.assertIn("disk full", store.broken)
        for j in ("j7", "j8"):
            self.assertEqual((done[j]["row"], done[j].get("requeue")), (None, None))
            self.assertIn("disk full", done[j]["error"])
        self.assertEqual((done["j9"]["row"], done["j9"].get("requeue")), (None, True))
        self.assertFalse(any((root / "fold").iterdir()))
        status = json.loads((root / "store" / "status.json").read_text())
        self.assertIn("disk full", status["broken"])
        # The worker gives its queued jobs back and may shut its host down
        # once they're taken and its flushes are up, or the grace is over.
        d = self.worker.dirs(root)
        (d["queue"] / "j7.json").write_text(json.dumps({"id": "j7"}))
        self.worker.give_back_queue(d, "its store is broken: x", "i-1")
        self.assertEqual(json.loads((d["done"] / "j7.json").read_text())["requeue"], True)
        self.assertFalse((d["queue"] / "j7.json").exists())
        now = time.time()
        self.assertFalse(self.worker.broken_done(d, store, now, now))
        self.assertTrue(self.worker.broken_done(d, store, now, now + self.worker.BROKEN_GRACE_S))
        for f in d["done"].glob("*.json"):
            f.unlink()
        self.assertTrue(self.worker.broken_done(d, store, now, now))
        # A job that ended into the store after its folder broke, before
        # serve saw it, waits in fold/ with nothing to fold or give it back:
        # serve gives back what waits (give_back_waiting), each job once.
        out = root / "work" / "j6" / "out"
        out.mkdir(parents=True)
        store.add("j6", {"id": "j6"}, {"id": "j6", "row": {}}, {}, out)
        (d["queue"] / "j5.json").write_text(json.dumps({"id": "j5"}))
        self.worker.give_back_waiting(d, store, "its store is broken: x", "i-1")
        self.assertEqual({j: json.loads((d["done"] / f"{j}.json").read_text())["requeue"] for j in ("j5", "j6")},
                         {"j5": True, "j6": True})
        self.assertEqual((store.folds(), list(d["queue"].iterdir())), ([], []))
        for f in d["done"].glob("*.json"):
            f.unlink()
        store.give_back(["j6"], "again", requeue=True)
        self.assertFalse((d["done"] / "j6.json").exists())
        self.assertTrue(self.worker.broken_done(d, store, now, now))

    def broken_waiting(self):
        """A broken store whose results the controller has taken, with j6
        ended into it since (waiting in fold/) and j5 queued."""
        def fold(store, wids):
            raise RuntimeError("disk full")

        root, store, _ = self.broken_store(fold, ["j8", "j7"], batch=1)
        self.assertIn("disk full", store.broken)
        d = self.worker.dirs(root)
        for f in d["done"].glob("*.json"):
            f.unlink()
        out = root / "work" / "j6" / "out"
        out.mkdir(parents=True)
        store.add("j6", {"id": "j6"}, {"id": "j6", "row": {}}, {}, out)
        (d["queue"] / "j5.json").write_text(json.dumps({"id": "j5"}))
        return root, store, d

    def test_serve_gives_back_what_waits_once_it_sees_its_store_broken(self):
        root, store, d = self.broken_waiting()
        real_sleep = time.sleep
        got, said, stop = collections.Counter(), [], threading.Event()

        def take():
            """The controller: each result counted and acked, what it says
            kept for the test's thread to check."""
            for f in d["done"].glob("*.json"):
                try:
                    res = json.loads(f.read_text())
                except (OSError, ValueError):
                    continue
                f.unlink(missing_ok=True)
                said.append((res["requeue"], res["error"]))
                got[res["id"]] += 1

        def controller():
            while not stop.is_set():
                take()
                real_sleep(0.02)

        for s in (signal.SIGTERM, signal.SIGINT):
            self.addCleanup(signal.signal, s, signal.getsignal(s))
        args = argparse.Namespace(dir=root, slots=1, job_timeout=60, idle_minutes=60, imds=False, imds_url=None,
                                  poweroff=False, run="r1", end_at=None, min_free_mb=0)
        t = threading.Thread(target=controller)
        t.start()
        try:
            with mock.patch.object(self.worker, "Store", return_value=store), \
                    mock.patch.object(self.worker, "BROKEN_GRACE_S", 120.0), \
                    mock.patch.object(self.worker.time, "sleep", lambda s: real_sleep(0.01)), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                began = time.monotonic()
                self.worker.serve(args)
                took = time.monotonic() - began
        finally:
            stop.set()
            t.join()
        take()
        # Both back once, and serve ends once they're taken, not at its grace.
        self.assertEqual(got, {"j5": 1, "j6": 1})
        self.assertEqual(said, [(True, "its store is broken: fold: disk full")] * 2)
        self.assertEqual((store.folds(), list(d["queue"].iterdir())), ([], []))
        self.assertLess(took, 60.0)
        self.assertEqual((root / "note").read_text(), "its store is broken: fold: disk full")
        self.assertTrue((root / "ending").exists())

    def test_two_give_backs_of_a_waiting_job_write_one_result(self):
        # break_down's on the folder's thread and serve's give_back_waiting
        # can give back one job at once: the second waits for the first
        # (Store.giving) and finds it taken.
        root, store, d = self.broken_waiting()
        real = self.worker.write_atomic
        entered, release, writes = threading.Event(), threading.Event(), []

        def write(path, text):
            if path.parent == d["done"]:
                writes.append(json.loads(text)["error"])
                if len(writes) == 1:
                    entered.set()
                    release.wait(120)
            real(path, text)

        with mock.patch.object(self.worker, "write_atomic", write):
            first = threading.Thread(target=store.give_back, args=(["j6"], "first", True))
            first.start()
            self.assertTrue(entered.wait(120))
            second = threading.Thread(target=store.give_back, args=(["j6"], "second", True))
            second.start()
            second.join(0.5)
            self.assertTrue(second.is_alive())
            release.set()
            first.join(120)
            second.join(120)
        self.assertEqual(writes, ["first"])
        self.assertEqual(json.loads((d["done"] / "j6.json").read_text())["error"], "first")
        self.assertEqual(store.folds(), [])

    def broken_host(self, fp, hid, **kw):
        return fp.Host(hid, "local", "-", fp.Spec(1, 1, 0, 1), 0.0, time.time(), state="ready", **kw)

    def broken_run(self, fp, hosts, items=(), testbed=None):
        """A Run of `hosts` whose give_back, take_group and the
        reconciling's state are the real ones."""
        run = mock.Mock(queue=collections.deque(), items={i.wid: i for i in items}, done=set(), hosts=hosts,
                        testbed=testbed, took=collections.defaultdict(set), waiting={}, local=False, backoff={},
                        order={}, seqs={})
        run.give_back.side_effect = lambda *a: fp.Run.give_back(run, *a)
        run.take_group.side_effect = lambda *a: fp.Run.take_group(run, *a)
        run.expected.return_value = 600.0
        return run

    def absorb(self, fp, run, host, **reply):
        base = {"done": [], "flushes": [], "running": [], "queued": [], "folding": [], "started": {},
                "store": None, "ending": None, "interrupting": None, "serving": True}
        run.take_done.side_effect = lambda *a: fp.Run.take_done(run, *a)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.absorb(run, host, {**base, **reply})

    def test_a_testbed_runs_fetch_holds_up_no_sync(self):
        """A sync that reports finished testbed runs returns while their out
        dirs download, a few at a time: each run is held (its host keeps it)
        until a later sync finds it here, a failed fetch starts again, and a
        run with nothing to fetch is done at once."""
        fp = farm_of(self.dir)
        gate = threading.Event()
        outcomes = {"w1": [False, True], "w2": [True]}
        started = []

        def fetch(host, res, staged):
            started.append(res["id"])
            gate.wait(120)
            if outcomes[res["id"]].pop(0):
                staged.mkdir(parents=True)
                return None
            return "connection reset"

        run, _ = self.fetch_run(fp, ["w1", "w2", "w3"], fetch)
        done = [{"id": "w1", "row": {}}, {"id": "w2", "row": {}}, {"id": "w3", "row": None}]
        run.sync.side_effect = lambda *a: {"done": [dict(r) for r in done]}
        host = self.broken_host(fp, "i-1")

        def exchange():
            t0 = time.monotonic()
            reply = fp.Run.exchange(run, host, [], [])
            self.assertLess(time.monotonic() - t0, 60)
            return [r["id"] for r in reply["done"]], [r["id"] for r in reply.get("held", [])]

        # One fetcher thread: w2 waits behind w1, and the sync waits for neither.
        with mock.patch.object(fp, "FETCH_RETRY_S", 0):
            self.assertEqual(exchange(), (["w3"], ["w1", "w2"]))
            self.assertEqual(started, ["w1"])
            gate.set()
            self.settle(run)
            self.assertTrue(run.wake.is_set())
            # w1's fetch failed and starts again; w2's came.
            self.assertEqual(exchange(), (["w2", "w3"], ["w1"]))
            self.settle(run)
            self.assertEqual(exchange(), (["w1", "w2", "w3"], []))
        self.assertEqual((started, run.fetching, run.fetch_failed), (["w1", "w2", "w1"], {}, {}))

    def fetch_run(self, fp, wids, fetch=None, hosts=(), kind="testbed"):
        """A Run of testbed matrix tb (its state self.dir/tb) whose jobs are
        `wids` (each job's id its wid), with the real fetch bookkeeping, on
        one fetcher thread, over `fetch` (else the real one, which takes a
        --local host's done/), and the real store and land."""
        m = mock.Mock(kind="testbed", state=self.dir / "tb")
        m.name = "tb"
        items = {w: fp.Item(mock.Mock(id=w, kind=kind, arm="main", commit="c", repeat=0, group=None)) for w in wids}
        fetcher = cf.ThreadPoolExecutor(max_workers=1)
        self.addCleanup(fetcher.shutdown, cancel_futures=True)
        run = mock.Mock(testbed=object(), ms=[m], items=items, owners={w: [(m, i.job)] for w, i in items.items()},
                        fetching={}, fetch_failed={}, fetch_spans=[], fetch_of={}, fetch_lock=threading.Lock(),
                        fetcher=fetcher,
                        wake=threading.Event(), local=True, hosts=list(hosts), done=set(), rows={},
                        ran=0, order={}, pending_rows={}, seen=collections.defaultdict(list))
        run.name = "r"
        real = ["fetched", "staged", "unstage", "end_host", "sweep_staged", "store", "store_testbed", "land",
                "land_jobs"]
        for name in real + ([] if fetch else ["fetch"]):
            getattr(run, name).side_effect = lambda *a, f=getattr(fp.Run, name): f(run, *a)
        if fetch:
            run.fetch.side_effect = fetch
        run.lines.side_effect = lambda m: m.state / "index.jsonl"
        return run, m

    def settle(self, run):
        for fut in list(run.fetching.values()):
            fut.result(120)

    def pack(self, path):
        """A run's out dir as its host packs it, at `path`."""
        out = self.dir / "packed" / "out"
        out.mkdir(parents=True, exist_ok=True)
        (out / "node-0.jsonl").write_text("{}\n")
        path.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(path, "w:gz") as t:
            t.add(out, arcname="out")
        return path

    def test_a_fetch_that_keeps_failing_waits_a_tick_and_then_fails_its_run(self):
        """A failed fetch wakes no one, and starts again only FETCH_RETRY_S
        after the sync that found it failed: syncs sooner (another fetch's
        end, a boot) start none. The sync that finds FETCH_TRIES failures
        fails the run, which absorb takes as a failed run (fail): one
        attempt spent, and the job queued again."""
        fp = farm_of(self.dir)
        run, _ = self.fetch_run(fp, ["w1"])
        run.attempts, run.queue = collections.Counter(), collections.deque()
        run.fail.side_effect = lambda *a: fp.Run.fail(run, *a)
        host = self.broken_host(fp, "i-1", dir=self.dir / "h1")  # no done/: each fetch fails at once
        host.assigned["w1"] = run.items["w1"]
        clock = [1000.0]

        def sync():
            res = {"id": "w1", "row": {"trace": "t"}}
            return fp.Run.fetched(run, host, res), res

        quiet = (contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()))
        with mock.patch.object(fp.time, "time", lambda: clock[0]), quiet[0], quiet[1]:
            for n in range(1, fp.FETCH_TRIES + 1):
                self.assertFalse(sync()[0])
                self.assertEqual(len(run.fetching), 1)
                self.settle(run)
                got, res = sync()
                if n < fp.FETCH_TRIES:
                    self.assertEqual((got, run.fetching, run.fetch_failed[("i-1", "w1")][0]), (False, {}, n))
                    clock[0] += fp.FETCH_RETRY_S - 1
                    self.assertFalse(sync()[0])
                    self.assertEqual(run.fetching, {})
                    clock[0] += 1
            self.assertTrue(got)
            self.assertIsNone(res["row"])
            self.assertRegex(res["error"], rf"didn't come from i-1 in {fp.FETCH_TRIES} tries: .*No such file")
        self.assertFalse(run.wake.is_set())
        self.assertEqual((run.fetching, run.fetch_failed), ({}, {}))
        self.absorb(fp, run, host, done=[res])
        run.store.assert_not_called()
        self.assertEqual((run.attempts, list(run.queue), host.assigned, host.acks),
                         ({"w1": 1}, [run.items["w1"]], {}, ["w1"]))

    def test_a_fetch_that_ends_after_the_last_sync_is_stored_as_its_host_goes(self):
        """A held run whose out dir comes after its host's last sync, before
        its notice's time, is stored as the host is lost then (drained), not
        run again; one still on its way runs again."""
        fp = farm_of(self.dir)
        a = self.broken_host(fp, "i-a")
        gate = threading.Event()

        def fetch(host, res, staged):
            if res["id"] == "w2":
                gate.wait(120)
            if host.state != "lost":
                staged.mkdir(parents=True)

        run, m = self.fetch_run(fp, ["w1", "w2"], fetch, hosts=[a])
        run.env_of.return_value = "e"
        self.addCleanup(gate.set)
        for name in ("lose", "requeue", "take_fetched", "take_done"):
            getattr(run, name).side_effect = lambda *a, f=getattr(fp.Run, name), **kw: f(run, *a, **kw)
        run.queue = collections.deque()
        a.assigned.update(w1=run.items["w1"], w2=run.items["w2"])
        done = [{"id": "w1", "row": {"trace": "t"}}, {"id": "w2", "row": {"trace": "t"}}]
        run.sync.side_effect = lambda *a: {"done": [dict(r) for r in done]}
        notice = time.time() + 120
        # The host's last sync: both held, their fetches started. w1's
        # comes after it; w2's is still on its way at the notice's time.
        self.absorb(fp, run, a, **fp.Run.exchange(run, a, [], []), interrupting=notice)
        self.assertEqual((sorted(a.held), a.deadline), (["w1", "w2"], notice))
        run.lose.assert_not_called()
        run.fetching[("i-a", "w1")].result(10)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.drained(run, notice)
        self.assertEqual(a.state, "lost")
        self.assertEqual((set(run.rows), run.done, run.ran), ({"w1"}, {"w1"}, 1))
        self.assertEqual((list(run.queue), a.drained), ([run.items["w2"]], 1))
        self.assertEqual(sorted(p.name for p in (m.state / "runs").iterdir()), ["w1"])

    def test_a_wind_down_drops_queued_runs_and_takes_fetched_ones_at_its_end(self):
        """A wind-down drops a testbed host's queued runs but not its running
        one or its held ones (their out dirs on their way), and at its end
        stores a held run whose out dir came after the last sync."""
        fp = farm_of(self.dir)
        a = self.broken_host(fp, "i-a")
        run, m = self.fetch_run(fp, ["w1", "w2", "w3", "w4"], hosts=[a])
        run.env_of.return_value = "e"
        for name in ("take_fetched", "take_done"):
            getattr(run, name).side_effect = lambda *a, f=getattr(fp.Run, name): f(run, *a)
        a.assigned.update({w: run.items[w] for w in ("w1", "w2", "w3", "w4")})
        a.running = {"w3"}
        a.held = {w: {"id": w, "row": {"trace": "t"}} for w in ("w1", "w2")}
        (m.state / "runs" / ".w1.i-a").mkdir(parents=True)
        with mock.patch.object(fp, "WIND_DOWN_S", 0), contextlib.redirect_stdout(io.StringIO()):
            fp.Run.wind_down(run, "the run ends")
        self.assertEqual(a.drop, ["w4"])
        self.assertEqual((set(run.rows), sorted(a.assigned), sorted(a.held)), ({"w1"}, ["w2", "w3"], ["w2"]))
        self.assertEqual(sorted(p.name for p in (m.state / "runs").iterdir()), ["w1"])

    def test_a_fetch_that_ends_after_its_host_is_lost_puts_nothing_in_place(self):
        """A host lost with a fetch under way (a notice's, a wind-down's, no
        sync): the fetch ends putting nothing where the run's rerun goes,
        and what was fetched from it but not stored goes. A run starts by
        clearing what's no host's of its, but a kept host's."""
        fp = farm_of(self.dir)
        a, b = self.broken_host(fp, "i-a"), self.broken_host(fp, "i-b")
        run, m = self.fetch_run(fp, ["w1"], hosts=[a, b])
        run.local = False
        packed = self.pack(self.dir / "w1.tar.gz")
        entered, gate = threading.Event(), threading.Event()

        def get(host, remote, dest):
            entered.set()
            gate.wait(120)
            shutil.copyfile(packed, dest)

        run.ssh.get.side_effect = get
        runs = m.state / "runs"
        for name in (".w1.i-b", ".w2.i-a"):
            (runs / name).mkdir(parents=True)
        self.assertFalse(fp.Run.fetched(run, a, {"id": "w1", "row": {}}))
        self.assertTrue(entered.wait(120))
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.lose(run, a, "no sync for 3 min", terminate_it=False)
            gate.set()
            run.fetcher.shutdown(wait=True)
        run.requeue.assert_called_once_with(a)
        self.assertEqual((a.state, run.fetching), ("lost", {}))
        self.assertEqual(sorted(p.name for p in runs.iterdir()), [".w1.i-b"])
        # As a run starts: a kept host's fetched dir stays, for its run
        # reported again; another's, and every fetch cut short, go. A
        # matrix another live run includes is left alone.
        (runs / ".w3.i-gone").mkdir()
        (runs / ".w4.i-b.tmp").mkdir()
        (runs / ".w5.i-b.tar.gz").write_text("")
        (runs / "w6").mkdir()
        other = mock.Mock(matrices=["tb"])
        other.name = "s"
        with mock.patch.object(fp, "live_runs", return_value=[other]):
            fp.Run.sweep_fetches(run)
        self.assertEqual(len(list(runs.iterdir())), 5)
        run.hosts = [b]
        other.name = "r"  # the run itself
        with mock.patch.object(fp, "live_runs", return_value=[other]):
            fp.Run.sweep_fetches(run)
        self.assertEqual(sorted(p.name for p in runs.iterdir()), [".w1.i-b", "w6"])

    def test_a_fetched_runs_row_records_its_tarballs_bytes_and_seconds(self):
        """A testbed run's row holds its tarball's bytes and its transfer's
        seconds, and the run's spans count it for its costs.jsonl line."""
        fp = farm_of(self.dir)
        host = self.broken_host(fp, "i-a", dir=self.dir / "ha")
        run, m = self.fetch_run(fp, ["w1"], hosts=[host])
        run.env_of.side_effect = lambda j: {"SECS": "30"}
        size = self.pack(host.dir / "done" / "w1.tar.gz").stat().st_size
        res = {"id": "w1", "row": {"trace": "t"}, "wall_s": 5.0}
        self.assertFalse(fp.Run.fetched(run, host, res))
        self.settle(run)
        self.assertTrue(fp.Run.fetched(run, host, res))
        host.assigned["w1"] = run.items["w1"]
        fp.Run.store(run, host, run.items["w1"], res)
        row = fp.read_jsonl(m.state / "rows.jsonl")[0]
        self.assertEqual(row["fetch_bytes"], size)
        self.assertGreaterEqual(row["fetch_s"], 0.0)
        self.assertEqual(([n for *_, n in run.fetch_spans], run.fetch_of), ([size], {}))

    def test_a_run_done_already_is_not_fetched_again(self):
        """A run reported again once it's done (a duplicate run's, its flush
        not acked; one that finished on another host first) starts no fetch:
        it's acked, and what came of it from that host goes, as does a fetch
        of it ending after."""
        fp = farm_of(self.dir)
        a, b = self.broken_host(fp, "i-a", dir=self.dir / "ha"), self.broken_host(fp, "i-b")
        started = []

        def fetch(host, res, staged):
            started.append((host.id, res["id"]))
            staged.mkdir(parents=True)

        run, m = self.fetch_run(fp, ["w1", "w2"], fetch, hosts=[a, b])
        runs = m.state / "runs"
        # w1 ran on i-a first: i-b's run of it, with a flush, is a duplicate.
        run.rows["w1"] = {"host": "i-a"}
        res = {"id": "w1", "row": {}, "flush": 4}
        self.assertFalse(fp.Run.fetched(run, b, dict(res)))
        self.settle(run)
        self.assertTrue(fp.Run.fetched(run, b, dict(res)))
        b.assigned["w1"] = run.items["w1"]
        self.absorb(fp, run, b, done=[dict(res)])
        self.assertEqual((b.acks, b.stored, run.done, list(runs.iterdir())), ([], {}, {"w1"}, []))
        self.assertTrue(fp.Run.fetched(run, b, dict(res)))
        self.absorb(fp, run, b, done=[dict(res)])
        self.assertEqual((b.acks, run.fetching), (["w1"], {}))
        # w2 finished on i-b first: i-a's report of it starts no fetch, and
        # what came of it from i-a goes.
        run.done.add("w2")
        (runs / ".w2.i-a").mkdir()
        self.assertTrue(fp.Run.fetched(run, a, {"id": "w2", "row": {}}))
        self.absorb(fp, run, a, done=[{"id": "w2", "row": {}}])
        self.assertEqual((a.acks, list(runs.iterdir())), (["w2"], []))
        self.pack(a.dir / "done" / "w2.tar.gz")
        with contextlib.redirect_stdout(io.StringIO()):
            why = fp.Run.fetch(run, a, {"id": "w2"}, runs / ".w2.i-a")
        self.assertEqual((why, list(runs.iterdir())), ("its run is done", []))
        self.assertEqual(started, [("i-b", "w1")])

    def test_a_lost_hosts_queued_fetches_never_start(self):
        """A host lost with fetches queued behind a live host's: they're
        cancelled, none of them downloads, and the live host's comes."""
        fp = farm_of(self.dir)
        a, b = self.broken_host(fp, "i-a"), self.broken_host(fp, "i-b")
        run, m = self.fetch_run(fp, ["w1", "w2", "w3"], hosts=[a, b])
        run.local = False
        packed = self.pack(self.dir / "w.tar.gz")
        entered, gate = threading.Event(), threading.Event()
        got = []

        def get(host, remote, dest):
            got.append((host.id, remote))
            entered.set()
            gate.wait(120)
            shutil.copyfile(packed, dest)

        run.ssh.get.side_effect = get
        # One fetcher thread: i-b's w1 downloads, i-a's w2 and w3 wait.
        self.assertFalse(fp.Run.fetched(run, b, {"id": "w1", "row": {}}))
        self.assertTrue(entered.wait(120))
        queued = []
        for w in ("w2", "w3"):
            self.assertFalse(fp.Run.fetched(run, a, {"id": w, "row": {}}))
            queued.append(run.fetching[("i-a", w)])
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.lose(run, a, "no sync for 3 min", terminate_it=False)
            self.assertTrue(all(f.cancelled() for f in queued))
            gate.set()
            self.settle(run)
            # One that starts after its host is lost fetches nothing either.
            why = fp.Run.fetch(run, a, {"id": "w2"}, fp.Run.staged(run, a, run.items["w2"]))
        self.assertEqual((why, got), ("its host is lost", [("i-b", "farm/done/w1.tar.gz")]))
        self.assertTrue(fp.Run.fetched(run, b, {"id": "w1", "row": {}}))
        self.assertEqual(sorted(p.name for p in (m.state / "runs").iterdir()), [".w1.i-b"])

    def test_a_run_stored_after_its_flush_landed_lands_then(self):
        """A run whose result was held while its flush landed (a testbed
        run's, its out dir on its way): stored after, its index line and
        ack come at once, for either kind, and a testbed run's out dir goes
        into place, over one no controller stored."""
        fp = farm_of(self.dir)
        for kind in ("test", "testbed"):
            with self.subTest(kind=kind):
                run, m = self.fetch_run(fp, ["w1"], kind=kind)
                host = self.broken_host(fp, f"i-{kind}")
                runs = m.state / "runs"
                shutil.rmtree(m.state, ignore_errors=True)
                (runs / f".w1.{host.id}").mkdir(parents=True)
                (runs / f".w1.{host.id}" / "new").touch()
                (runs / "w1").mkdir()
                (runs / "w1" / "old").touch()
                fp.Run.land(run, host, 3, {"seq": 3, "reads": "r"})
                res = {"id": "w1", "row": {"trace": "t"}, "flush": 3, "wall_s": 5.0}
                with mock.patch.object(fp, "bin_hash", return_value="h"):
                    fp.Run.store(run, host, run.items["w1"], res)
                index = m.state / ("rows.jsonl" if kind == "testbed" else "index.jsonl")
                self.assertEqual([r["reads"] for r in run.pending_rows[index]], ["r"])
                self.assertEqual((host.acks, host.stored, host.flush_acks), (["w1"], {}, [3]))
                if kind == "testbed":
                    self.assertEqual(sorted(p.name for p in runs.iterdir()), ["w1"])
                    self.assertEqual([p.name for p in (runs / "w1").iterdir()], ["new"])

    def test_a_noticed_testbed_host_drains_while_it_holds_finished_runs(self):
        """At a spot notice a testbed host gives back its running run, but
        not a finished one whose out dir is on its way (held): it drains,
        is lost once that's in, or at the notice's time; with none it's
        lost at once."""
        fp = load_farm_py()
        w1, w2 = fp.Item(mock.Mock(id="w1")), fp.Item(mock.Mock(id="w2"))
        a = self.broken_host(fp, "i-a")
        run = self.broken_run(fp, [a], [w1, w2], testbed=mock.Mock())
        a.assigned.update(w1=w1, w2=w2)
        now = time.time()
        notice = now + 120
        held = [{"id": "w1", "row": {}}]
        self.absorb(fp, run, a, held=held, running=["w2"], started={"w2": now - 10}, interrupting=notice)
        run.lose.assert_not_called()
        self.assertEqual((a.deadline, list(a.assigned), list(run.queue), a.drop), (notice, ["w1"], [w2], []))
        self.assertEqual(fp.Run.take(run, a), [])
        # w2 killed, given back once; w1 still on its way.
        self.absorb(fp, run, a, done=[{"id": "w2", "row": None, "requeue": True}], held=held,
                    interrupting=notice)
        self.absorb(fp, run, a, held=held, interrupting=notice)
        run.lose.assert_not_called()
        self.assertEqual((list(a.assigned), list(run.queue), a.drop), (["w1"], [w2], []))
        # w1 is in: stored, and the host, holding nothing, is AWS's.
        self.absorb(fp, run, a, done=[{"id": "w1", "row": {}}], interrupting=notice)
        run.store.assert_called_once_with(a, w1, {"id": "w1", "row": {}})
        run.lose.assert_called_once_with(
            a, "spot interruption notice; its finished runs are in, and it's left for AWS to reclaim",
            terminate_it=False)
        # Still holding one at the notice's time: lost then, AWS's, and the
        # run goes back (lose's requeue).
        b = self.broken_host(fp, "i-b")
        run = self.broken_run(fp, [b], [w1], testbed=mock.Mock())
        b.assigned["w1"] = w1
        self.absorb(fp, run, b, held=held, interrupting=notice)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.drained(run, notice - 1)
            run.lose.assert_not_called()
            fp.Run.drained(run, notice)
        run.lose.assert_called_once_with(b, "its interruption is due; left for AWS to reclaim", terminate_it=False)
        # Nothing finished: lost at the notice.
        c = self.broken_host(fp, "i-c")
        run = self.broken_run(fp, [c], [w2], testbed=mock.Mock())
        c.assigned["w2"] = w2
        self.absorb(fp, run, c, running=["w2"], started={"w2": now - 10}, interrupting=notice)
        run.lose.assert_called_once()
        self.assertTrue(run.lose.call_args.args[1].startswith("spot interruption notice; left for AWS"))

    def test_a_broken_stores_host_drains_giving_each_job_back_once(self):
        fp = load_farm_py()
        broken = {"broken": "Traceback\nfold: disk full", "error": None}
        q1, y = fp.Item(mock.Mock(id="q1")), fp.Item(mock.Mock(id="y"))
        a, b = self.broken_host(fp, "i-a"), self.broken_host(fp, "i-b")
        run = self.broken_run(fp, [a, b], [q1, y], testbed=mock.Mock())
        a.assigned.update(q1=q1, y=y)
        ending = time.time() + 300
        # The sync that says `broken`, before serve gave anything back: q1
        # still queued there, y ended into fold/. Each goes back once, at
        # the queue's head, and the host drains until its worker's
        # `ending`, taking nothing (a testbed run's take_group too).
        self.absorb(fp, run, a, queued=["q1"], folding=["y"], store=broken, ending=ending)
        run.lose.assert_not_called()
        run.give_back.assert_called_once()
        self.assertEqual((a.broken, a.deadline, a.assigned, list(run.queue)),
                         ("fold: disk full", ending, {}, [q1, y]))
        self.assertEqual((a.drop, a.given), (["q1", "y"], {"q1", "y"}))
        self.assertEqual(fp.Run.take(run, a), [])
        run.testbed = None
        self.assertEqual(fp.Run.take(run, a), [])
        # B takes q1. The next sync still lists y as folding and brings
        # q1's requeue result (serve gave its queue back): A takes neither
        # back, and neither is queued again.
        run.queue.remove(q1)
        b.assigned["q1"] = q1
        requeued = lambda j: {"id": j, "row": None, "error": "its store is broken", "requeue": True}
        self.absorb(fp, run, a, done=[requeued("q1")], folding=["y"], store=broken, ending=ending)
        self.assertEqual((a.assigned, list(run.queue), list(b.assigned)), ({}, [y], ["q1"]))
        # Serve gives y back too (give_back_waiting); B takes it first.
        run.queue.remove(y)
        b.assigned["y"] = y
        self.absorb(fp, run, a, done=[requeued("y")], store=broken, ending=ending)
        self.assertEqual((list(run.queue), sorted(b.assigned), a.given), ([], ["q1", "y"], set()))
        # Lost at its `ending`, terminated: no notice left it to AWS.
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.drained(run, ending - 1)
            run.lose.assert_not_called()
            fp.Run.drained(run, ending)
        run.lose.assert_called_once_with(a, "its store is broken (fold: disk full) and its drain is over")
        self.assertFalse(a.ends_itself())

    def test_a_broken_stores_host_ends_by_its_worker_its_notice_or_its_bound(self):
        fp = load_farm_py()
        broken = {"broken": "fold: disk full", "error": None}
        # A worker that gives no `ending`: BROKEN_WAIT_S from the sync.
        a = self.broken_host(fp, "i-a")
        run = self.broken_run(fp, [a])
        with mock.patch.object(fp.time, "time", return_value=1000.0):
            self.absorb(fp, run, a, store=broken)
        self.assertEqual(a.deadline, 1000.0 + fp.BROKEN_WAIT_S)
        # Once its worker has ended and it holds nothing, it's lost at once,
        # terminated (--local's too, which no idle retirement reaches).
        self.absorb(fp, run, a, store=broken, serving=False)
        run.lose.assert_called_once_with(a, "its store is broken (fold: disk full) and its worker has ended",
                                         terminate_it=True)
        # A spot notice after the break is recorded: the pool backs off and
        # the host ends at the notice, AWS's, not terminated.
        a = self.broken_host(fp, "i-b")
        run = self.broken_run(fp, [a])
        ending = time.time() + 300
        self.absorb(fp, run, a, store=broken, ending=ending)
        notice = time.time() + 100.0
        self.absorb(fp, run, a, store=broken, ending=ending, interrupting=notice)
        self.assertEqual((a.deadline, list(run.backoff)), (notice, [("local", "-")]))
        self.assertIsNotNone(a.interrupted)
        self.assertTrue(a.ends_itself())
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.drained(run, notice)
        run.lose.assert_called_once_with(a, "its interruption is due; left for AWS to reclaim", terminate_it=False)
        # The notice first, then the break: still AWS's at the notice.
        a = self.broken_host(fp, "i-c")
        run = self.broken_run(fp, [a])
        self.absorb(fp, run, a, interrupting=notice)
        self.absorb(fp, run, a, store=broken, ending=ending, interrupting=notice)
        self.assertEqual((a.deadline, a.broken, a.ends_itself()), (notice, "fold: disk full", True))
        # Both in one reply: recorded, given back once.
        a = self.broken_host(fp, "i-d")
        run = self.broken_run(fp, [a], [fp.Item(mock.Mock(id="q2"))])
        a.assigned["q2"] = run.items["q2"]
        self.absorb(fp, run, a, queued=["q2"], store=broken, ending=ending, interrupting=notice)
        run.give_back.assert_called_once()
        self.assertEqual((a.deadline, a.interrupted is not None, [i.wid for i in run.queue]), (notice, True, ["q2"]))
        # With nothing left to run, retire_idle terminates a drained broken
        # host (no notice), where it leaves an interrupted one to AWS.
        a, c = self.broken_host(fp, "i-e"), self.broken_host(fp, "i-f")
        run = self.broken_run(fp, [a, c])
        self.absorb(fp, run, a, store=broken, ending=ending)
        self.absorb(fp, run, c, store=broken, ending=ending, interrupting=notice)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.retire_idle(run, time.time())
        self.assertEqual(run.lose.call_args_list, [
            mock.call(a, "its store is broken (fold: disk full) and it holds nothing"),
            mock.call(c, "nothing left for it while it drained; left for AWS to reclaim", terminate_it=False)])
        # Without `broken`, nothing.
        a = self.broken_host(fp, "i-g")
        run = self.broken_run(fp, [a])
        self.absorb(fp, run, a, store={"broken": None, "error": None})
        run.lose.assert_not_called()
        run.give_back.assert_not_called()
        self.assertEqual((a.broken, a.deadline, a.ends_itself()), (None, None, False))

    def test_a_job_given_back_that_its_worker_still_lists_stays_given(self):
        fp = load_farm_py()
        broken = {"broken": "fold: disk full", "error": None}
        q1, y = fp.Item(mock.Mock(id="q1")), fp.Item(mock.Mock(id="y"))
        a, b = self.broken_host(fp, "i-a"), self.broken_host(fp, "i-b")
        run = self.broken_run(fp, [a, b], [q1, y])
        a.assigned.update(q1=q1, y=y)
        ending = time.time() + 300
        self.absorb(fp, run, a, queued=["q1"], folding=["y"], store=broken, ending=ending)
        self.assertEqual((list(run.queue), a.drop), ([q1, y], ["q1", "y"]))
        # B takes both before A's drop lands and its worker gives y back: A's
        # next sync still lists q1 queued and y folding, which the
        # reconciling leaves A's given (Host.given), not its own again for
        # the drain to give back a second time, B's runs beside.
        run.queue.clear()
        b.assigned.update(q1=q1, y=y)
        self.absorb(fp, run, a, queued=["q1"], folding=["y"], store=broken, ending=ending)
        self.assertEqual((a.assigned, list(run.queue), a.given, a.drop), ({}, [], {"q1", "y"}, ["q1", "y"]))
        self.assertNotIn("i-a", run.took["q1"] | run.took["y"])

    def test_a_host_whose_syncs_fail_past_ssh_grace_is_terminated_unless_it_ends_itself(self):
        fp = load_farm_py()
        now = time.time()
        hosts = [self.broken_host(fp, "i-ok"),
                 self.broken_host(fp, "i-broken", broken="fold: disk full", deadline=now + 300),
                 self.broken_host(fp, "i-noticed", broken="fold: disk full", deadline=now + 100, interrupted=now),
                 self.broken_host(fp, "i-hours", deadline=now + 300)]

        def failed(*_):
            f = cf.Future()
            f.set_exception(RuntimeError("ssh: connect timed out"))
            return f

        run = mock.Mock(hosts=hosts, local=False, priced=now, testbed=None, queue=collections.deque(), peak_slots=0)
        run.take.return_value = []
        run.pool.submit.side_effect = failed
        run.lose.side_effect = lambda *a, **kw: fp.Run.lose(run, *a, **kw)
        with mock.patch.object(fp, "terminate") as terminate, \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            fp.Run.tick(run, now)
            fp.Run.tick(run, now + fp.SSH_GRACE)
            run.lose.assert_not_called()
            fp.Run.tick(run, now + fp.SSH_GRACE + 1)
        # Each is lost; AWS ends one with a notice, the instance one at its
        # --hours end, and the rest, a broken store's without a notice among
        # them, are terminated.
        self.assertEqual([c.args[0] for c in run.lose.call_args_list], hosts)
        self.assertEqual([c.kwargs["terminate_it"] for c in run.lose.call_args_list], [True, True, False, False])
        self.assertEqual(terminate.call_args_list, [mock.call("", ["i-ok"]), mock.call("", ["i-broken"])])

    def poison(self, batch):
        def fold(store, wids):
            if "jA" in wids:
                raise RuntimeError("poison")
            for w in wids:
                store.give_back([w], None, requeue=False)
            return len(wids)

        _, store, done = self.broken_store(fold, ["jA", "jB"], batch=batch)
        self.assertIsNone(store.broken)
        self.assertIn("poison", done["jA"]["error"])
        self.assertIsNone(done["jA"].get("requeue"))
        self.assertIsNotNone(done["jB"])

    def test_a_job_that_breaks_every_fold_fails_alone(self):
        self.poison(None)

    def test_a_job_that_breaks_its_fold_alone_fails_alone(self):
        # As a testbed host folds: one job a batch.
        self.poison(1)

    def test_a_batch_whose_job_fails_on_its_own_data_by_the_real_fold_folds_none(self):
        real = self.worker.Store.fold

        def fold(store, wids):
            # jC folds for real (its tables fail: its own data); every other
            # fold raises.
            if wids == ["jC"]:
                return real(store, wids)
            raise RuntimeError("disk full")

        # jA fails alone. Then jB and jC, a batch of two, fail their fold:
        # folded one by one, jB fails alone and jC on its own data, which
        # folds none. Two jobs failed alone with nothing folded between, so
        # the store breaks.
        _, store, done = self.broken_store(fold, ["jA"], batch=2, later=["jB", "jC"], testbed=["jC"])
        self.assertIsNotNone(store.broken, "the store breaks")
        self.assertIn("disk full", store.broken)
        self.assertIn("no node lines", done["jC"]["error"])
        for j in ("jA", "jB", "jC"):
            self.assertIsNone(done[j].get("requeue"), j)
        for j in ("jA", "jB"):
            self.assertIn("disk full", done[j]["error"])

    def test_a_retried_job_that_breaks_its_folds_counts_once(self):
        calls = []

        def fold(store, wids):
            calls.append(list(wids))
            raise RuntimeError("poison")

        # jA fails alone, the controller retries it (the same id), and it
        # fails alone again: one job, not the store's fault.
        _, store, done = self.broken_store(fold, ["jA"], batch=1, again=["jA"])
        self.assertEqual(calls, [["jA"]] * (2 * self.worker.FOLD_TRIES))
        self.assertIsNone(store.broken)
        self.assertIn("poison", done["jA"]["error"])
        self.assertIsNone(done["jA"].get("requeue"))

    def test_a_fold_whose_jobs_fail_on_their_own_data_folds_none(self):
        def fold(store, wids):
            if wids == ["jB"]:
                # Its own data won't fold (FoldError, a testbed run's
                # tables): failed, nothing raised, nothing folded.
                store.give_back(["jB"], "its own data", requeue=False)
                return 0
            raise RuntimeError("disk full")

        # jA and jC fail alone with only jB's failure between: the store
        # breaks.
        _, store, done = self.broken_store(fold, ["jA", "jB", "jC"], batch=1)
        self.assertIsNotNone(store.broken, "the store breaks")
        self.assertIn("disk full", store.broken)
        self.assertEqual(done["jB"]["error"], "its own data")
        for j in ("jA", "jC"):
            self.assertIn("disk full", done[j]["error"])
            self.assertIsNone(done[j].get("requeue"))

    def test_a_stored_runs_tables_are_the_folders_and_their_failure_fails_it(self):
        root = self.host_root()
        sink = self.dir / "sink"
        (root / "policy.json").write_text(json.dumps({"dir": str(sink)}))
        args = mock.Mock(run="r1", instance="i-1", policy=str(root / "policy.json"), rotate_mb=100.0, duckdb=None)
        job = {"id": "j1", "kind": "testbed", "bin": "b.tar.gz", "matrix": "tb", "arm": "main", "repeat": 1,
               "cell": "star-3-10", "knobs": {}, "fields": [], "tables_pending": True}
        host = {"steal_pct": 0.5, "node_lines_min": 40, "wall_s": 60.0}
        outs = {}
        for jid in ("j1", "j2"):
            out = root / "work" / jid / "out"
            out.mkdir(parents=True)
            outs[jid] = out
        (outs["j2"] / "fail").touch()
        with mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.dir / "sim-db")}):
            store = self.worker.Store(root, args)
            for jid, out in outs.items():
                store.add(jid, {**job, "id": jid}, {"id": jid, "row": dict(host)}, dict(host), out)
            store.close(60)
        done = json.loads((root / "done" / "j1.json").read_text())
        self.assertEqual((done["flush"], done["key"]), (0, "tb-0123456789abcdef"))
        self.assertEqual(done["row"]["steal_pct"], 0.5)
        failed = json.loads((root / "done" / "j2.json").read_text())
        self.assertIsNone(failed["row"])
        self.assertIn("no node lines", failed["error"])
        self.assertEqual(failed["tables_error"], failed["error"])
        self.assertNotIn("flush", failed)

    def test_tables_that_fail_say_why(self):
        root = self.host_root()
        out = root / "work" / "j2" / "out"
        out.mkdir(parents=True)
        (out / "fail").touch()
        dest, meta, why = self.worker.testbed_tables(root, {"bin": "b.tar.gz"}, out)
        self.assertEqual((dest, meta), (None, None))
        self.assertIn("no node lines", why)
        # A bundle without TABLES_BIN writes none, and says nothing.
        (root / "trees" / "b" / "artifacts" / "TABLES_BIN").unlink()
        self.assertEqual(self.worker.testbed_tables(root, {"bin": "b.tar.gz"}, out), (None, None, None))

    def test_a_run_with_a_node_that_never_ran_fails(self):
        root = self.host_root()
        work = root / "work" / "j3"
        out = work / "out"
        out.mkdir(parents=True)
        (out / "node-0.jsonl").write_text('{"t_ms": 1}\n')
        (out / "node-1.jsonl").write_text("")
        (out / "node-1.err").write_text("testbed_node: --join-at: invalid digit found in string\n")
        r = mock.Mock(at=1.0, job={"id": "j3"})
        res = self.worker.finish_testbed(root, r, work, True)
        self.assertNotIn("row", res)
        self.assertEqual(res["error"], "node-1.jsonl without lines: testbed_node: --join-at: invalid digit found "
                                       "in string")

    def test_a_stored_runs_line_waits_for_its_flush(self):
        d = self.dir
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env |= {"GIT_DIR": str(d / ".git"), "GIT_WORK_TREE": str(d), "GIT_CONFIG_NOSYSTEM": "1",
                "HOME": str(d), "SIM_DB_ROOT": str(d / "sim-db")}
        p = mock.patch.dict(os.environ, env, clear=True)
        p.start()
        self.addCleanup(p.stop)
        subprocess.run(["git", "init", "-q"], cwd=d, check=True)
        (d / "crates").mkdir()
        (d / "crates" / "x").write_text("x")
        for cmd in (["add", "crates"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x"]):
            subprocess.run(["git", *cmd], cwd=d, check=True)
        commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=d, check=True, capture_output=True,
                                text=True).stdout.strip()
        fp = farm_of(d)
        (d / "tb.toml").write_text(TESTBED_MATRIX.format(commit=commit))
        m = fp.Matrix(str(d / "tb.toml"))
        m.resolve()
        self.assertEqual((m.cell, m.knobs), ("star-3-10", {"STRIMS_SIM_ARRIVALS": "trickle"}))
        # Each repeat takes its own JOINS, which its id hashes.
        jobs = sorted(m.jobs(), key=lambda j: j.repeat)
        self.assertEqual([dict(j.env)["JOINS"] for j in jobs], ["1:3 2:9 3:14", "1:5 2:6 3:18"])
        self.assertEqual(len({j.id for j in jobs}), 2)
        short = d / "short.toml"
        short.write_text(TESTBED_MATRIX.format(commit=commit).replace("repeats = 2", "repeats = 4"))
        with self.assertRaises(SystemExit) as e:
            fp.Matrix(str(short))
        self.assertIn("fewer values than the 4 repeats", str(e.exception))
        args = mock.Mock(local=True, s3_region=None, s3_bucket=None, verify=0, fresh=False)
        with contextlib.redirect_stdout(io.StringIO()):
            run = fp.Run([m], args)
            m.state.mkdir(parents=True, exist_ok=True)
        self.assertTrue(run.stores)
        host = fp.Host("local", "local", "-", fp.Spec(1, 1, 0, 1), 0.0, time.time(), state="ready")
        run.sink_dir = d / "sink"
        first, second = sorted(run.queue, key=lambda i: i.job.repeat)
        w = run.wire(first, host)
        self.assertEqual((w["cell"], w["knobs"], w["repeat"], w["matrix"], w["arm"], w["commit"]),
                         ("star-3-10", {"STRIMS_SIM_ARRIVALS": "trickle"}, 1, "tb", "main", first.job.commit))
        self.assertIn("binary_sha256", w)
        rows = m.state / "rows.jsonl"
        res = {"row": {"steal_pct": 0.5}, "flush": 3, "key": "tb-0123456789abcdef", "wall_s": 60.0, "exit": 0}
        run.store(host, first, res)
        run.flush_rows()
        self.assertFalse(rows.exists())
        self.assertEqual(host.stored, {first.wid: 3})
        run.land(host, 3, {"reads": False})
        run.flush_rows()
        line, = fp.read_jsonl(rows)
        self.assertEqual((line["id"], line["key"], line["src"], line["repeat"]),
                         (first.job.id, "tb-0123456789abcdef", "farm/" + run.name + "/local/3", 1))
        self.assertEqual(line["row"], {"steal_pct": 0.5})
        self.assertEqual(host.acks, [first.wid])
        # One that stored nothing (no TABLES_BIN) has its line at once.
        run.store(host, second, {"row": {"steal_pct": 0.1}, "wall_s": 60.0, "exit": 0})
        self.assertEqual([r.get("key") for r in fp.read_jsonl(rows)], ["tb-0123456789abcdef", None])
        # report names the farm run holding the stored run's tables, the
        # lake's to read, and counts the one without tables; it groups
        # nothing, and a testbed matrix takes no [report].
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fp.report(m, [], None)
        self.assertEqual(out.getvalue().splitlines(), [
            f"farm/{run.name}: 1 runs, in the lake once `python3 hack/sim-db/simdb.py pull --run {run.name}` and "
            "`simdb.py index` take them in",
            f"1 runs without tables (no TABLES_BIN), their out dirs alone: {m.state / 'runs'}", "",
            "2/2 jobs have rows"])
        # A run's closing report is of the commits it resolved when it
        # began, not of what its refs name by its end; the CLI's matrix,
        # unresolved, resolves them.
        for rep in (m, fp.Matrix(str(d / "tb.toml"))):
            out = io.StringIO()
            with contextlib.redirect_stdout(out), \
                    mock.patch.object(rep, "resolve", side_effect=AssertionError("resolved again")) \
                    if rep is m else contextlib.nullcontext():
                fp.report(rep, [], None)
            self.assertEqual(out.getvalue().splitlines()[-1], "2/2 jobs have rows")
        with self.assertRaises(SystemExit) as e:
            fp.report(m, [], ["VIEWERS"])
        self.assertIn("takes no --where or --group", str(e.exception))
        (d / "rep.toml").write_text(TESTBED_MATRIX.format(commit=commit) + '[report]\ngroup = ["arm"]\n')
        with self.assertRaises(SystemExit) as e:
            fp.Matrix(str(d / "rep.toml"))
        self.assertIn("takes no [report]", str(e.exception))

    def test_a_testbed_runs_estimate_prices_a_host_per_group(self):
        d = self.dir
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env |= {"GIT_DIR": str(d / ".git"), "GIT_WORK_TREE": str(d), "GIT_CONFIG_NOSYSTEM": "1",
                "HOME": str(d), "SIM_DB_ROOT": str(d / "sim-db")}
        p = mock.patch.dict(os.environ, env, clear=True)
        p.start()
        self.addCleanup(p.stop)
        subprocess.run(["git", "init", "-q"], cwd=d, check=True)
        (d / "hack" / "testbed").mkdir(parents=True)
        commits = []
        for arm in ("main", "other"):
            (d / "hack" / "testbed" / "run.sh").write_text(arm)
            for cmd in (["add", "hack"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", arm]):
                subprocess.run(["git", *cmd], cwd=d, check=True)
            commits.append(subprocess.run(["git", "rev-parse", "HEAD"], cwd=d, check=True, capture_output=True,
                                          text=True).stdout.strip())
        commit, other = commits
        fp = farm_of(d)
        # Two arms paired, 3 repeats, two sizes: 6 groups of 2 jobs.
        (d / "e.toml").write_text(TESTBED_MATRIX.format(commit=commit).replace("repeats = 2", "repeats = 3")
                                  .replace('[arms]\nmain = "', '[arms]\nother = "' + other + '"\nmain = "')
                                  + '[axes]\nVIEWERS = ["3", "15"]\n')
        m = fp.Matrix(str(d / "e.toml"))
        m.resolve()
        m.state.mkdir(parents=True)
        # The 3-viewer jobs of arm main have an earlier run of 100 s.
        fp.append_jsonl(m.state / "rows.jsonl", [{"id": "old", "kind": "testbed", "arm": "main", "wall_s": 100.0,
                                                  "env": {"SECS": "30", "VIEWERS": "3", "JOINS": "x"}}])
        args = mock.Mock(local=False, s3_region="r1", s3_bucket="b", verify=0, max_vcpus=None, work_per_boot=2, fresh=False)
        with contextlib.redirect_stdout(io.StringIO()):
            run = fp.Run([m], args)
        cheap = fp.Pool("c6a.xlarge", "r1a", "s", fp.Spec(4, 4, 8, 1), 0.04, "r1")
        dear = fp.Pool("c7a.xlarge", "r1b", "s", fp.Spec(4, 4, 8, 1), 0.05, "r1")
        run.pools = [cheap, dear]
        run.regions = {"r1": fp.Region("r1", "", {}, "", ("", ""), budget=16)}
        est = run.estimate()
        self.assertEqual((est["jobs"], est["timed"]), (12, 6))
        # The budget's 16 vCPUs hold 4 hosts: the cheap type's pool takes
        # its half of the budget, the next pool the rest.
        self.assertEqual((est["instances"], est["slots"], est["slots_by_region"]), (4, 4, {"r1": 4}))
        model = {v: fp.testbed_model_s({"VIEWERS": v, "SECS": "30"}, True) for v in ("3", "15")}
        self.assertEqual(model["3"], 8 + 30 + 15 + fp.TABLES_S)
        self.assertEqual(model["15"], 8 + 1.5 * 12 + 30 + 15 + fp.TABLES_S)
        # Each 3-viewer group: both arms timed by the earlier 100 s (arms
        # aside), each 15-viewer group by the model.
        loads = sorted([200.0] * 3 + [2 * model["15"]] * 3, reverse=True)
        busy = [0.0] * 4
        for g in loads:
            h = busy.index(min(busy))
            busy[h] += g
        b = est["boot_s"]
        images = fp.IMAGES_S["native"]
        self.assertGreaterEqual(est["model_wall_s"], round(b + max(busy) + 2 * fp.TICK))
        self.assertLessEqual(est["model_wall_s"], round(b + max(busy) + 2 * fp.TICK + 2 * images))
        text = run.say_estimate(est)
        self.assertIn("6 timed by their matrices' earlier runs, 6 by run.sh's timing", text)
        self.assertIn("4 instances of 4 cores", text)
        self.assertEqual(set(est), {"jobs", "have_rows", "timed", "work_slot_h", "boot_s", "instances", "slots",
                                    "slots_by_region", "model_wall_s", "model_cost", "past_runs", "wall_s",
                                    "cost", "s3_cost", "host_wall_s", "host_cost", "fetch_bytes",
                                    "downlink_bytes_s", "downlink_runs", "downlink_wall_s", "downlink_set",
                                    "egress_cost"})
        # 12 small runs: the downlink bound sets neither wall, and holds no
        # host.
        self.assertEqual((est["downlink_set"], est["wall_s"] >= est["downlink_wall_s"]), ([], True))
        self.assertEqual((est["model_wall_s"], est["model_cost"]), (est["host_wall_s"], est["host_cost"]))
        self.assertIn("the downlink bound sets neither wall", text)
        self.assertIn("12 by FETCH_BYTES_PER_VIEWER_S", text)
        # Recorded fetches: 2 GB for a 3-viewer run of SECS 30, which sizes
        # the 3-viewer jobs and, per viewer-second, the 15-viewer ones, at
        # the 10 MB/s the last run's fetches moved: the downlink sets both
        # walls, the hosts wait out its tail, and the bytes are egress.
        fp.append_jsonl(m.state / "rows.jsonl", [{"id": "f", "kind": "testbed", "arm": "main", "wall_s": 100.0,
                                                  "host": "h", "fetch_bytes": 2_000_000_000, "fetch_s": 50.0,
                                                  "env": {"SECS": "30", "VIEWERS": "3", "JOINS": "y"}}])
        fp.append_jsonl(fp.COSTS, [{"run": "x", "kind": "testbed", "fetch_bytes": 10**9, "fetch_active_s": 100}])
        with contextlib.redirect_stdout(io.StringIO()):
            big = fp.Run([m], args)
        big.pools, big.regions = run.pools, run.regions
        est = big.estimate()
        nbytes = 6 * 2_000_000_000 + 6 * 15 * 30 * 2_000_000_000 / 90
        self.assertEqual((est["fetch_bytes"], est["downlink_bytes_s"], est["downlink_runs"]),
                         (round(nbytes), 10**7, 1))
        self.assertEqual(est["downlink_set"], ["model", "quote"])
        self.assertEqual((est["model_wall_s"], est["wall_s"]), (est["downlink_wall_s"], est["downlink_wall_s"]))
        self.assertGreaterEqual(est["downlink_wall_s"], round(b + nbytes / 10**7 + 2 * fp.TICK))
        self.assertGreater(est["model_cost"], est["host_cost"])
        self.assertEqual(est["cost"], round(est["model_cost"], 2))
        self.assertEqual(est["egress_cost"], round(nbytes / fp.GB * fp.EGRESS_USD_PER_GB, 2))
        text = big.say_estimate(est)
        self.assertIn(f"${est['egress_cost']:.2f} of egress", text)
        self.assertIn("6 sized by their matrices' earlier fetches, 6 by the recorded bytes per viewer-second", text)
        self.assertIn("the downlink bound sets the model's wall and the quote's", text)
        # Two host_cores in one set: refused, as run refuses it.
        (d / "f.toml").write_text(TESTBED_MATRIX.format(commit=commit).replace("host_cores = 4", "host_cores = 8"))
        f = fp.Matrix(str(d / "f.toml"))
        f.resolve()
        with self.assertRaises(SystemExit) as e, contextlib.redirect_stdout(io.StringIO()):
            fp.Run([m, f], args)
        self.assertIn("want one host_cores", str(e.exception))

    def test_a_hosts_tail_wait_is_its_rank_or_its_share_of_the_span_if_less(self):
        # An even fleet waits by rank; an uneven one's short hosts by their
        # share of the span, its long one all of the tail; an idle host
        # none; and none past the tail.
        tail = 600.0

        def shares(busy):
            return [round(w / tail, 9) for w in fp.tail_waits(busy, tail)]

        self.assertEqual(shares([300.0] * 4), [0.25, 0.5, 0.75, 1.0])
        self.assertEqual(shares([900.0, 100.0, 100.0, 100.0]), [1.0] + [round(1 / 9, 9)] * 3)
        self.assertEqual(shares([0.0, 900.0]), [0.0, 1.0])
        self.assertEqual((fp.tail_waits([], tail), fp.tail_waits([0.0], tail)), ([], [0.0]))
        for busy in ([300.0] * 4, [900.0, 100.0, 100.0, 100.0], [100.0, 200.0, 400.0, 800.0], [5.0, 900.0, 899.0]):
            self.assertLessEqual(max(fp.tail_waits(busy, tail)), tail, busy)


class Fleet:
    """The instances a Run launches, as AWS and their workers have them: a
    boot in a zone of `failing` fails, as one with no SSH does, `fail_s`
    after its launch, or with `fail_when`, once a tick finds
    `fail_when(run, fleet)`: every one booting then together, or with
    `split` one a tick, each in its launch order. That tick (Run.drained,
    after its boots) returns once they have, and the next tick's boots sees
    them. Until then a boot waits as bootstrap does (Run.booting: a host
    lost or a run stopping ends it). Any other is up at once, and its
    worker runs each testbed job it's given for `job_s`, one at a time,
    then gives back its row in a flush of its own, which has landed by
    then. Each launch is kept with its zone, time and whether launches were
    held then (Run.boots_held); each failed boot with its time and how many
    jobs the run had queued then; each termination's time, and each job's
    end."""

    def __init__(self, failing, job_s, fail_when=None, fail_s=0.1, split=False):
        self.failing, self.job_s, self.fail_when, self.fail_s = set(failing), job_s, fail_when, fail_s
        self.split = split
        self.run = None
        self.lock = threading.Lock()
        self.launched: list[tuple[str, str, float, str | None]] = []
        self.failed: list[tuple[float, int, int]] = []
        self.region_of: dict[str, str] = {}
        self.gone: dict[str, float] = {}
        self.ended: list[float] = []
        self.workers: dict[str, dict] = {}
        # The failing boots' turns, as they started, how many may fail, and
        # the ticks so far.
        self.turns = 0
        self.allowed = 0
        self.ticks = 0

    def running(self) -> bool:
        with self.lock:
            return any(w["running"] for w in self.workers.values())

    def tick(self, run):
        """Lets failing boots fail, as fail_when and split say, and returns
        once they have."""
        self.ticks += 1
        if not self.fail_when or not self.fail_when(run, self):
            return
        with self.lock:
            if self.turns == len(self.failed) or self.allowed > len(self.failed):
                return
            self.allowed = len(self.failed) + 1 if self.split else self.turns
        deadline = time.monotonic() + 10
        while len(self.failed) < self.allowed and time.monotonic() < deadline:
            time.sleep(0.005)

    def launch(self, name, pool, region, user_data):
        with self.lock:
            hid = f"i-{len(self.launched)}"
            self.launched.append((hid, pool.zone, time.monotonic(), self.run.boots_held(time.time())))
            self.region_of[hid] = region.name
        return hid

    def terminate(self, region, ids):
        with self.lock:
            for i in ids:
                self.gone.setdefault(i, time.monotonic())

    def instances(self, region, run):
        with self.lock:
            return [{"InstanceId": i, "State": {"Name": "running"}} for i, r in self.region_of.items()
                    if r == region and i not in self.gone]

    def bootstrap(self, run, host):
        if host.zone in self.failing:
            t0 = time.monotonic()
            with self.lock:
                turn = self.turns
                self.turns += 1
            while time.monotonic() - t0 < 30:
                run.booting(host)
                if turn < self.allowed if self.fail_when else time.monotonic() - t0 >= self.fail_s:
                    break
                time.sleep(0.005)
            with self.lock:
                self.failed.append((time.monotonic(), len(run.queue), self.ticks))
            raise RuntimeError("no SSH after 10 minutes: ")
        host.ip = "192.0.2.1"
        host.running_at = host.ssh_at = host.up_at = host.ready_at = time.time()
        return None

    def sync(self, run, host, jobs, acks, flush_acks=(), flush=False, wind_down=None):
        drop = list(host.drop)
        now = time.monotonic()
        with self.lock:
            w = self.workers.setdefault(host.id, {"queued": [], "running": {}, "done": {}, "flushes": set(), "seq": 0})
            for wid in acks:
                w["done"].pop(wid, None)
            w["flushes"] -= set(flush_acks)
            w["queued"] = [j for j in w["queued"] if j not in drop] + [i.wid for i in jobs]
            for wid, t0 in list(w["running"].items()):
                if now - t0 >= self.job_s:
                    del w["running"][wid]
                    self.ended.append(now)
                    w["done"][wid] = {"id": wid, "row": {"node_lines": 1}, "wall_s": self.job_s, "exit": 0,
                                      "flush": w["seq"]}
                    w["flushes"].add(w["seq"])
                    w["seq"] += 1
            if w["queued"] and not w["running"]:
                w["running"][w["queued"].pop(0)] = now
            reply = {"done": list(w["done"].values()), "running": list(w["running"]), "queued": list(w["queued"]),
                     "folding": [], "started": {}, "flushes": [{"seq": s, "reads": False} for s in w["flushes"]],
                     "store": None, "serving": True, "interrupting": None, "ending": None, "note": None}
        host.drop = [x for x in host.drop if x not in drop]
        return reply


class BootFailures(unittest.TestCase):
    """A run whose instances' boots fail: a launched one's pool is skipped,
    and its zone, region or type once boots failed in two of its types,
    zones or regions within a boot's timeout, a skip and their latency
    since one passed there (one holding every pool, once in three pools),
    twice as long each time it fails again once its skip lapsed; the
    instances up keep their jobs, queued ones go to other pools, and the
    run ends once they're done. Booting ones nothing needs (nothing queued
    or waiting) are retired, which is no failed boot. Failures since a boot
    last passed in three pools that span two regions and two types, or
    skip every pool, stop the launches, instances up or not, and with none
    up or booting, the run, its jobs left undone and said so; two bad
    pools stop nothing. A slow boot skips its pool. An adopted instance's
    boot counts for and against nothing. Run.run's loop over a Fleet of
    stand-ins: AWS's calls, the boots and the workers' syncs."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-farm-boots-")
        self.addCleanup(tmp.cleanup)
        self.dir = d = Path(tmp.name)
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, sig, signal.getsignal(sig))
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env |= {"GIT_DIR": str(d / ".git"), "GIT_WORK_TREE": str(d), "GIT_CONFIG_NOSYSTEM": "1",
                "HOME": str(d), "SIM_DB_ROOT": str(d / "sim-db")}
        p = mock.patch.dict(os.environ, env, clear=True)
        p.start()
        self.addCleanup(p.stop)
        subprocess.run(["git", "init", "-q"], cwd=d, check=True)
        (d / "crates").mkdir()
        (d / "crates" / "x").write_text("x")
        for cmd in (["add", "crates"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x"]):
            subprocess.run(["git", *cmd], cwd=d, check=True)
        commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=d, check=True, capture_output=True,
                                text=True).stdout.strip()
        self.fp = fp = farm_of(d)
        self.addCleanup(lambda: [f.close() for f in fp.log.files])
        # Six testbed jobs, a group each.
        (d / "tb.toml").write_text(TESTBED_MATRIX.format(commit=commit) + '[axes]\nVIEWERS = ["3", "5", "7"]\n')
        self.m = fp.Matrix(str(d / "tb.toml"))
        self.m.resolve()
        spec = fp.Spec(4, 4, 32, 1)
        # r2c is the cheapest, and takes three hosts (half r2's budget); r1c
        # two (half r1's); r2a, dearer, of another type, is r2's spare.
        self.pools = [fp.Pool("r7a.xlarge", "r2c", "s", spec, 0.030, "r2"),
                      fp.Pool("r7a.xlarge", "r1c", "s", spec, 0.032, "r1"),
                      fp.Pool("c7a.xlarge", "r2a", "s", spec, 0.036, "r2")]

    def run_with(self, fleet, budgets=(("r1", 16), ("r2", 24)), more=()):
        """Run.run of the matrix over `fleet`, each region's budget
        `budgets`' and `more` patched in too: the run, its result (or the
        SystemExit it raised) and its log."""
        fp, pools = self.fp, self.pools

        def setup_aws(run):
            run.ssh, run.sweep = None, ["r1", "r2"]
            run.regions = {r: fp.Region(r, "", {}, "", ("", ""), [p for p in pools if p.region == r], budget=b,
                                        next_budget=float("inf")) for r, b in budgets}
            run.pools = sorted(pools, key=fp.pool_order)
            run.priced = time.time() + 3600
            run.backoff, run.slow, run.last_stuck = {}, {}, 0.0
            run.user_data = run.state / "user-data.sh"

        args = argparse.Namespace(local=False, s3_region="r1", s3_bucket="b", verify=0, max_vcpus=None,
                                  max_region_vcpus=None, work_per_boot=2, keep=False, hours=6, job_timeout=60,
                                  idle_minutes=15, rotate_mb=512, imds_url=None, slots=None)
        drained = fp.Run.drained
        patches = [(fp, "TICK", 0.05), (fp, "DRAIN_TICK", 0.05), (fp, "launch", fleet.launch),
                   (fp.Run, "drained", lambda run, now: (fleet.tick(run), drained(run, now))[1]),
                   (fp, "terminate", fleet.terminate), (fp, "farm_instances", fleet.instances),
                   (fp.Run, "setup_aws", setup_aws), (fp.Run, "bootstrap", lambda run, h: fleet.bootstrap(run, h)),
                   (fp.Run, "sync", lambda run, *a, **k: fleet.sync(run, *a, **k)),
                   (fp.Run, "fetch", lambda run, host, res, staged: staged.mkdir(parents=True, exist_ok=True)), *more]
        with contextlib.ExitStack() as stack:
            for obj, name, value in patches:
                stack.enter_context(mock.patch.object(obj, name, value))
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            run = fleet.run = fp.Run([self.m], args)
            try:
                got = run.run()
            except SystemExit as e:
                got = e
        return run, got, (self.m.state / "farm.log").read_text()

    def finished_alike(self, run, code, log, fleet, hosts):
        """The run ended as one whose boots all passed would: 0, every job's
        line written once its flush landed, from one of `hosts` (zones'),
        no stop, hold or wind-down, and every launch made unheld."""
        self.assertEqual(code, 0, log)
        for said in ("keep failing", "stopping", "launching none", "flush what they hold", "left undone"):
            self.assertNotIn(said, log)
        self.assertEqual([held for *_, held in fleet.launched if held], [])
        rows = self.fp.read_jsonl(self.m.state / "rows.jsonl")
        good = {hid for hid, z, _, _ in fleet.launched if z in hosts}
        self.assertEqual(len({r["id"] for r in rows}), 6)
        self.assertLessEqual({r["host"] for r in rows}, good)
        self.assertTrue(all(r["src"].startswith(f"farm/{run.name}/i-") for r in rows))
        self.assertFalse(self.fp.read_jsonl(self.fp.COSTS)[-1]["interrupted"])

    def cycles(self, log, fleet, backoff):
        """r2's retries (r2c, r2a, every boot failing): each failure skips
        all of r2, so each retry once its skip lapsed fails again and doubles
        it, and launches no more than r2's budget holds (6 hosts). Checks
        that, and returns how many there were: the distinct lengths of r2's
        skips, in the log's order."""
        lengths = [float(s) for s in re.findall(r"skipping every pool of r2 for ([\d.]+) s", log)]
        distinct = [x for k, x in enumerate(lengths) if k == 0 or x != lengths[k - 1]]
        self.assertGreaterEqual(len(distinct), 2, log)
        self.assertEqual(distinct, [backoff * 2 ** k for k in range(len(distinct))])
        into = sum(1 for _, z, _, _ in fleet.launched if z in ("r2c", "r2a"))
        self.assertLessEqual(into, 6 * len(distinct), fleet.launched)
        return len(distinct)

    def queued_jobs_case(self, split):
        # r2c's three boots fail, no SSH, as the run's other hosts run their
        # first jobs, with jobs still queued, which keep r2c's booting till
        # then. One pool's failures hold nothing: the queued jobs go to r2a,
        # the next pool with room, up to its half of r2's budget.
        fleet = Fleet({"r2c"}, job_s=1.0, fail_when=lambda run, fleet: fleet.running(), split=split)
        run, code, log = self.run_with(fleet)
        self.finished_alike(run, code, log, fleet, {"r1c", "r2a"})
        zones = collections.Counter(z for _, z, _, _ in fleet.launched)
        self.assertEqual(zones, {"r2c": 3, "r1c": 2, "r2a": 3}, fleet.launched)
        self.assertTrue(all(t < min(fleet.failed)[0] for _, z, t, _ in fleet.launched if z == "r2c"))
        self.assertEqual(len(fleet.failed), 3)
        lost = "bootstrap failed: no SSH after 10 minutes: ; skipping r7a.xlarge in r2c for 10 min;"
        self.assertEqual(log.count(lost), 3, log)
        self.assertNotIn("nothing left to boot for", log)
        self.assertTrue(all(queued > 0 for _, queued, _ in fleet.failed), fleet.failed)
        self.assertGreater(run.boot_skips[("pool", "r7a.xlarge", "r2c")].until, time.time())
        self.assertFalse(run.boot_skipped(self.pools[2], time.time()))
        return fleet

    def test_a_pools_failing_boots_skip_it_while_the_instances_up_run_the_queue(self):
        fleet = self.queued_jobs_case(split=False)
        self.assertEqual(len({tick for *_, tick in fleet.failed}), 1, fleet.failed)

    def test_a_pools_boots_failing_tick_by_tick_end_the_run_alike(self):
        fleet = self.queued_jobs_case(split=True)
        self.assertEqual(len({tick for *_, tick in fleet.failed}), 3, fleet.failed)

    def test_a_pool_that_takes_the_first_wave_and_fails_leaves_the_run_to_the_others(self):
        # r2's budget lets r2c, the cheapest, take all six: their boots all
        # fail, and the jobs go to r1c and r2a.
        fleet = Fleet({"r2c"}, job_s=0.3, fail_s=0.1)
        run, code, log = self.run_with(fleet, budgets=(("r1", 16), ("r2", 48)))
        self.finished_alike(run, code, log, fleet, {"r1c", "r2a"})
        zones = collections.Counter(z for _, z, _, _ in fleet.launched)
        self.assertEqual(zones["r2c"], 6, fleet.launched)
        self.assertEqual(sorted(z for _, z, t, _ in fleet.launched if t < min(fleet.failed)[0]), ["r2c"] * 6)
        self.assertEqual((len(fleet.failed), zones["r1c"]), (6, 2))
        self.assertGreater(zones["r2a"], 0)

    def test_a_bad_region_is_skipped_twice_as_long_each_time_it_fails_again(self):
        # r2's pools fail every boot, r1's one pool is full: r2 is retried
        # each time its skip lapses (POOL_BACKOFF 0.2 s), its skips doubling,
        # until nothing is queued. One region never holds the launches.
        fleet = Fleet({"r2c", "r2a"}, job_s=0.6, fail_s=0.05)
        run, code, log = self.run_with(fleet, more=[(self.fp, "POOL_BACKOFF", 0.2)])
        self.finished_alike(run, code, log, fleet, {"r1c"})
        self.cycles(log, fleet, 0.2)

    def test_one_host_up_bounds_the_relaunches_of_boots_that_keep_failing(self):
        # One host passes and every other boot fails, their skips lapsing
        # within the run (POOL_BACKOFF 0.3 s), which lasts about 2.5 s: the
        # doubling skips (0.3, 0.6, 1.2 s) give r2 four tries at most, where
        # a fixed one would give it one about every 0.4 s, and the host up
        # runs every job.
        fleet = Fleet({"r2c", "r2a"}, job_s=0.3, fail_s=0.1)
        run, code, log = self.run_with(fleet, budgets=(("r1", 8), ("r2", 24)),
                                       more=[(self.fp, "POOL_BACKOFF", 0.3)])
        self.finished_alike(run, code, log, fleet, {"r1c"})
        zones = collections.Counter(z for _, z, _, _ in fleet.launched)
        self.assertEqual(zones["r1c"], 1, fleet.launched)
        self.assertLessEqual(self.cycles(log, fleet, 0.3), 4)
        self.assertEqual(len(fleet.failed), len(fleet.launched) - 1)

    def test_booting_instances_nothing_needs_are_retired_and_skip_no_pool(self):
        # r2c's boots hang (no SSH for minutes) as the other hosts take the
        # last jobs. Once nothing is queued, they're retired: terminated as
        # those jobs run, nothing launched after, no boot failed and no pool
        # skipped, and the run ends on those jobs, 0.
        fleet = Fleet({"r2c"}, job_s=1.0, fail_when=lambda run, fleet: False)
        run, code, log = self.run_with(fleet)
        self.finished_alike(run, code, log, fleet, {"r1c", "r2a"})
        self.assertEqual(run.boot_since_pass, [])
        bad = sorted(hid for hid, z, _, _ in fleet.launched if z == "r2c")
        for hid in bad:
            self.assertIn(f"] terminating {hid}: nothing left to boot for\n", log)
        retired = max(fleet.gone[hid] for hid in bad)
        self.assertLess(retired, max(fleet.ended))
        self.assertFalse([launch for launch in fleet.launched if launch[2] > min(fleet.gone[h] for h in bad)])
        self.assertEqual(fleet.failed, [])
        self.assertNotIn("bootstrap failed", log)
        self.assertEqual((run.boot_skips, run.boot_fails), ({}, []))

    def test_nothing_is_launched_with_nothing_queued_or_waiting(self):
        # A test run whose instance holds more jobs than its slots, wanting
        # capacity for them: a new instance could take none of them.
        fp = self.fp
        busy = fp.Host("i-1", "c7a.8xlarge", "r1a", fp.Spec(32, 16, 64, 1), 1.0, 0.0, state="ready", region="r1")
        busy.assigned = {f"j{k}": fp.Item(mock.Mock(id=f"j{k}")) for k in range(3)}
        run = mock.Mock(hosts=[busy], testbed=None, queue=collections.deque(), waiting={}, done=set(),
                        launches_held=False, pools=[])
        run.boots_held.return_value = None
        run.wanted.return_value = 5.0
        run.pick.return_value = None
        run.take_lost.return_value = 0.0
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fp.Run.scale(run, time.time())
            # Only the lost launches' readings (take_lost of none wanted).
            run.take_lost.assert_called_once_with(mock.ANY, 0.0)
            run.pick.assert_not_called()
            # A job queued again: the same instance's needs launch, and a
            # pick of none, with an instance up, says it when failed boots
            # skip pools.
            run.queue.append(fp.Item(mock.Mock(id="j9")))
            fp.Run.scale(run, time.time())
            run.pick.assert_called()
            self.assertEqual(out.getvalue(), "")
            run.pools, run.last_stuck = ["p1", "p2"], 0.0
            run.boot_skipped.side_effect = lambda p, now: p == "p1"
            fp.Run.scale(run, time.time())
        self.assertRegex(out.getvalue(), r"^\[[\d:]+\] no pool fits the budget or has capacity, 1 of the 2 skipped "
                                         r"for failed boots; waiting\n$")

    def test_boots_that_fail_with_none_up_stop_the_launches_then_the_run(self):
        # Every pool fails, in both regions and of both types: the launches
        # are held (the spread, or every pool skipped), then the run stops.
        fleet = Fleet({"r2c", "r1c", "r2a"}, job_s=1.0)
        run, got, log = self.run_with(fleet)
        self.assertIsInstance(got, SystemExit)
        self.assertRegex(str(got.code), r"^instances keep failing to bootstrap: (\d+ boots failed in 3 pools since "
                                        r"one last passed, in 2 regions and 2 types|boots failed in 3 pools since "
                                        r"one last passed, skipping all 3), and none is up; the last: no SSH after "
                                        r"10 minutes: ; stopping$")
        # Nothing launched once held (r2a, the one pool with room, at most
        # twice more), and the run stopped once every boot had ended.
        self.assertEqual([held for *_, held in fleet.launched if held], [])
        self.assertLessEqual(len(fleet.launched), 8, fleet.launched)
        self.assertEqual(len(fleet.failed), len(fleet.launched))
        self.assertIn("] stopping: instances keep failing to bootstrap", log)
        self.assertTrue(log.rstrip().endswith("] 6 of 6 jobs left undone"), log[-500:])
        self.assertTrue(self.fp.read_jsonl(self.fp.COSTS)[-1]["interrupted"])

    def boot_run(self, *pools):
        """A Run of `pools` ((type, zone, region)) whose boot_failed,
        boot_passed, boot_skipped and boots_held are the real ones."""
        fp = self.fp
        run = mock.Mock(hosts=[], boot_why="", launches_held=False, boot_fails=[], boot_since_pass=[],
                        last_pass=float("-inf"), boot_passes={}, boot_skips={},
                        pools=[fp.Pool(t, z, "s", fp.Spec(4, 4, 32, 1), 0.03, r) for t, z, r in pools])
        run.boot_skipped.side_effect = lambda p, now, since=float("-inf"): fp.Run.boot_skipped(run, p, now, since)
        return run

    def boot_host(self, t, z, r, state="booting"):
        return self.fp.Host(f"i-{z}-{t}", t, z, self.fp.Spec(4, 4, 32, 1), 0.03, 0.0, state=state, region=r)

    def fail_boot(self, run, t, z, r, at=1000.0):
        return self.fp.Run.boot_failed(run, self.boot_host(t, z, r), "no SSH", at)

    def skipped(self, run, at=1001.0):
        return sorted((p.type, p.zone) for p in run.pools if self.fp.Run.boot_skipped(run, p, at))

    def test_failures_skip_a_pool_its_zone_region_or_type_until_one_passes(self):
        fp, fail, skipped = self.fp, self.fail_boot, self.skipped
        run = self.boot_run(("t1", "r1a", "r1"), ("t2", "r1a", "r1"), ("t3", "r1b", "r1"), ("t4", "r1c", "r1"),
                            ("t1", "r2a", "r2"), ("t2", "r2b", "r2"), ("t1", "r3a", "r3"))
        self.assertEqual(fail(run, "t1", "r1a", "r1"), "skipping t1 in r1a for 10 min")
        self.assertEqual((skipped(run), len(run.boot_since_pass)), ([("t1", "r1a")], 1))
        # A second type in r1a: the zone, t2's pool there too.
        self.assertEqual(fail(run, "t2", "r1a", "r1"), "skipping every pool of r1a for 10 min (boots of 2 types "
                                                       "failed in r1a within 22 min, with none passing since)")
        self.assertEqual(skipped(run), [("t1", "r1a"), ("t2", "r1a")])
        # A second zone of r1: the region, t4's untried pool in r1c too.
        self.assertEqual(fail(run, "t3", "r1b", "r1"), "skipping every pool of r1 for 10 min (boots failed in 2 "
                                                       "zones of r1 within 22 min, with none passing since)")
        self.assertEqual(skipped(run), [("t1", "r1a"), ("t2", "r1a"), ("t3", "r1b"), ("t4", "r1c")])
        # t1 in a second region: t1 everywhere, r3's too, but not r2's t2.
        # It counts with an instance up as without.
        run.hosts = [self.boot_host("t2", "r2b", "r2", state="ready")]
        self.assertEqual(fail(run, "t1", "r2a", "r2"), "skipping t1 in every region for 10 min (t1's failed in 2 "
                                                       "regions within 22 min, with none passing since)")
        self.assertEqual(set(skipped(run)) - {("t1", "r1a"), ("t2", "r1a"), ("t3", "r1b"), ("t4", "r1c")},
                         {("t1", "r2a"), ("t1", "r3a")})
        self.assertEqual(len(run.boot_since_pass), 4)
        # A t1 boot that passes in r3 lifts t1's skip, r3a's, and the
        # failures since a pass; r2a's own skip stays, as do r1's.
        fp.Run.boot_passed(run, self.boot_host("t1", "r3a", "r3"), 1001.0)
        self.assertEqual((run.boot_since_pass, run.last_pass), ([], 1001.0))
        self.assertEqual(skipped(run), [("t1", "r1a"), ("t1", "r2a"), ("t2", "r1a"), ("t3", "r1b"), ("t4", "r1c")])
        # A t1 failure since counts that pass: r3's alone is no spread.
        self.assertEqual(fail(run, "t1", "r3a", "r3", at=1002.0), "skipping t1 in r3a for 10 min")
        # A boot timeout and a skip later, the failures before count no
        # more: r1b fails alone, and its pool, failing again once its skip
        # lapsed, is skipped twice as long.
        later = 1000.0 + fp.BOOT_WINDOW_S + 5
        self.assertEqual(skipped(run, later), [])
        self.assertEqual(fail(run, "t3", "r1b", "r1", at=later), "skipping t3 in r1b for 20 min")
        self.assertEqual(skipped(run, later + 1), [("t3", "r1b")])

    def test_a_second_wave_failing_a_boot_timeout_after_the_first_counts_with_it(self):
        # t1 fails in z1 at 1000 s; a second wave, launched a tick after its
        # skip lapsed, fails a boot timeout and its last SSH try's 30 s
        # later: z1 is skipped.
        fp = self.fp
        at = 1000.0 + fp.POOL_BACKOFF + fp.TICK + fp.BOOT_TIMEOUT_S + 32
        self.assertGreater(at, 1000.0 + fp.BOOT_TIMEOUT_S + fp.POOL_BACKOFF)
        run = self.boot_run(("t1", "z1", "r1"), ("t2", "z1", "r1"), ("t1", "z2", "r1"))
        self.fail_boot(run, "t1", "z1", "r1", at=1000.0)
        self.assertEqual(self.fail_boot(run, "t2", "z1", "r1", at=at),
                         "skipping every pool of z1 for 10 min (boots of 2 types failed in z1 within 22 min, with "
                         "none passing since)")
        self.assertEqual(self.skipped(run, at + 1), [("t1", "z1"), ("t2", "z1")])

    def test_a_scope_failing_again_once_its_skip_lapsed_is_skipped_twice_as_long(self):
        run = self.boot_run(("t1", "z1", "r1"), ("t2", "z2", "r1"))
        # Failing again while skipped (the same wave): as long, from then.
        self.assertEqual(self.fail_boot(run, "t1", "z1", "r1", at=1000.0), "skipping t1 in z1 for 10 min")
        self.assertEqual(self.fail_boot(run, "t1", "z1", "r1", at=1100.0), "skipping t1 in z1 for 10 min")
        self.assertEqual(run.boot_skips[("pool", "t1", "z1")].until, 1700.0)
        # Once lapsed: 20, then 40 min.
        self.assertEqual(self.fail_boot(run, "t1", "z1", "r1", at=1800.0), "skipping t1 in z1 for 20 min")
        self.assertEqual(self.fail_boot(run, "t1", "z1", "r1", at=3100.0), "skipping t1 in z1 for 40 min")
        # A pass there between: 10 min again.
        self.fp.Run.boot_passed(run, self.boot_host("t1", "z1", "r1"), 5600.0)
        self.assertEqual(self.fail_boot(run, "t1", "z1", "r1", at=5700.0), "skipping t1 in z1 for 10 min")

    def test_launches_wait_for_failures_across_regions_and_types_or_every_pool_skipped(self):
        fp = self.fp
        run = self.boot_run(("t1", "r1a", "r1"), ("t2", "r2a", "r2"), ("t1", "r2b", "r2"))
        # One pool's failures, however many: its skip handles them.
        for at in (1000.0, 1000.1, 1000.2, 1000.3):
            self.fail_boot(run, "t1", "r1a", "r1", at=at)
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))
        # Two regions of one type: still the type's skip.
        self.fail_boot(run, "t1", "r2b", "r2")
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))
        # And a second type: the launches wait.
        self.fail_boot(run, "t2", "r2a", "r2")
        self.assertEqual(fp.Run.boots_held(run, 1001.0), "6 boots failed in 3 pools since one last passed, in 2 "
                                                         "regions and 2 types")
        # A pass ends that, and the skips set before it hold nothing.
        fp.Run.boot_passed(run, self.boot_host("t1", "r1b", "r1"), 1002.0)
        self.assertIsNone(fp.Run.boots_held(run, 1003.0))
        # One region, one type, two pools: once both failed, every pool is
        # skipped and they wait; once the skips lapse, no more.
        run = self.boot_run(("t1", "z1", "r1"), ("t1", "z2", "r1"))
        self.fail_boot(run, "t1", "z1", "r1")
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))
        self.fail_boot(run, "t1", "z2", "r1")
        self.assertEqual(fp.Run.boots_held(run, 1001.0),
                         "boots failed in 2 pools since one last passed, skipping all 2")
        self.assertIsNone(fp.Run.boots_held(run, 1000.0 + fp.POOL_BACKOFF + 1))

    def test_two_bad_pools_hold_nothing_however_many_boots_a_wave_put_in_them(self):
        # A wave's three boots in t1/r1a and two in t2/r2b fail at once, in
        # two regions and of two types: the two pools' skips explain them,
        # and the launches go to the others. A third pool failing with them
        # holds the launches.
        fp = self.fp
        run = self.boot_run(("t1", "r1a", "r1"), ("t2", "r2b", "r2"), ("t3", "r1b", "r1"), ("t3", "r2a", "r2"))
        for at, (t, z, r) in enumerate([("t1", "r1a", "r1")] * 3 + [("t2", "r2b", "r2")] * 2):
            self.assertEqual(self.fail_boot(run, t, z, r, at=1000.0 + at / 10), f"skipping {t} in {z} for 10 min")
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))
        self.assertEqual(self.skipped(run), [("t1", "r1a"), ("t2", "r2b")])
        self.fail_boot(run, "t3", "r2a", "r2", at=1000.6)
        self.assertEqual(fp.Run.boots_held(run, 1001.0), "6 boots failed in 3 pools since one last passed, in 2 "
                                                         "regions and 3 types")

    def test_a_run_of_one_region_skips_only_two_bad_pools_and_launches_on(self):
        # Two zones' unrelated failures in a run of one region skip their
        # pools, not the region, which would leave none and hold the
        # launches (stopping a run with none up): r1c and its t1 take them.
        # A third pool failing since the last pass skips the region, and
        # the launches wait.
        fp = self.fp
        run = self.boot_run(("t1", "r1a", "r1"), ("t2", "r1b", "r1"), ("t1", "r1c", "r1"), ("t2", "r1c", "r1"))
        self.assertEqual(self.fail_boot(run, "t1", "r1a", "r1"), "skipping t1 in r1a for 10 min")
        self.assertEqual(self.fail_boot(run, "t2", "r1b", "r1"), "skipping t2 in r1b for 10 min")
        self.assertEqual(self.skipped(run), [("t1", "r1a"), ("t2", "r1b")])
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))
        self.assertEqual(self.fail_boot(run, "t1", "r1c", "r1"), "skipping every pool of r1 for 10 min (boots failed "
                                                                 "in 3 zones of r1, with none passing since)")
        self.assertEqual(len(self.skipped(run)), 4)
        self.assertEqual(fp.Run.boots_held(run, 1001.0),
                         "boots failed in 3 pools since one last passed, skipping all 4")
        # A type that is every pool's, alike: t1 failing in two regions of a
        # run of t1 alone skips its two pools, not t1.
        run = self.boot_run(("t1", "r1a", "r1"), ("t1", "r2a", "r2"), ("t1", "r3a", "r3"))
        self.fail_boot(run, "t1", "r1a", "r1")
        self.assertEqual(self.fail_boot(run, "t1", "r2a", "r2"), "skipping t1 in r2a for 10 min")
        self.assertEqual(self.skipped(run), [("t1", "r1a"), ("t1", "r2a")])
        self.assertIsNone(fp.Run.boots_held(run, 1001.0))

    def test_a_run_of_one_region_counts_its_failed_pools_since_a_pass_whenever_they_fail(self):
        # One instance a wave, each failing a boot cycle (a boot timeout
        # and a tick, or more) after the last: the third pool fails past
        # BOOT_WINDOW_S of the first, and still skips the region, holding
        # the launches, as boots_held counts them; a pass between counts
        # the third alone.
        fp = self.fp
        for cycle in (645.0, 670.0, 2000.0):
            run = self.boot_run(("t1", "r1a", "r1"), ("t1", "r1b", "r1"), ("t1", "r1c", "r1"))
            for i, z in enumerate(("r1a", "r1b", "r1c")):
                said = self.fail_boot(run, "t1", z, "r1", at=1000.0 + i * cycle)
            at = 1000.0 + 2 * cycle + 1
            self.assertEqual(said, "skipping every pool of r1 for 10 min (boots failed in 3 zones of r1, with "
                                   "none passing since)", cycle)
            self.assertEqual((len(self.skipped(run, at)), fp.Run.boots_held(run, at)),
                             (3, "boots failed in 3 pools since one last passed, skipping all 3"), cycle)
        run = self.boot_run(("t1", "r1a", "r1"), ("t1", "r1b", "r1"), ("t1", "r1c", "r1"))
        self.fail_boot(run, "t1", "r1a", "r1", at=1000.0)
        self.fail_boot(run, "t1", "r1b", "r1", at=1645.0)
        fp.Run.boot_passed(run, self.boot_host("t1", "r1a", "r1"), 1700.0)
        self.assertEqual(self.fail_boot(run, "t1", "r1c", "r1", at=2290.0), "skipping t1 in r1c for 10 min")
        self.assertIsNone(fp.Run.boots_held(run, 2291.0))

    def test_a_pinned_run_takes_another_type_once_its_own_pools_fail_then_holds(self):
        # A testbed run's first type comes first (cheapest), not alone: once
        # failed boots skip both of its pools at once (their skips doubling
        # as they fail again), the next launch is of the other type, which
        # may boot. Its pool failing too, every pool of the run has failed
        # since one passed: the region is skipped and the launches held,
        # and with none up the run stops (scale).
        fp = self.fp
        run = self.boot_run(("t1", "r1a", "r1"), ("t1", "r1b", "r1"), ("t2", "r1c", "r1"))
        run.backoff, run.slow, run.pinned = {}, {}, "t1"
        run.regions = {"r1": fp.Region("r1", "", {}, "", ("", ""), run.pools, budget=64)}
        run.room.return_value, run.pool_cap.return_value = 64, 32
        picked, at = [], 1000.0
        while fp.Run.boots_held(run, at) is None and len(picked) < 10:
            p = fp.Run.pick(run, 1.0, at)
            picked.append((p.type, p.zone))
            at += 645.0
            self.fail_boot(run, p.type, p.zone, p.region, at=at)
        self.assertEqual(picked, [("t1", "r1a"), ("t1", "r1b"), ("t1", "r1a"), ("t1", "r1b"), ("t2", "r1c")])
        self.assertEqual((self.skipped(run, at), fp.Run.boots_held(run, at)),
                         ([("t1", "r1a"), ("t1", "r1b"), ("t2", "r1c")],
                          "boots failed in 3 pools since one last passed, skipping all 3"))

    def test_a_slow_boot_skips_its_pool_unless_no_other_fits(self):
        fp = self.fp

        def booted(t, z, took, adopted=False):
            h = fp.Host(f"i-{z}-{t}-{took}", t, z, fp.Spec(4, 4, 32, 1), 0.03, 0.0, region="r1", state="ready",
                        adopted=adopted)
            h.launched, h.ready_at = 1000.0, 1000.0 + took
            return h

        run = mock.Mock(hosts=[], slow={})
        slow = booted("t1", "r1c", 400.0)
        # No other pool's boot to time it against: none is slow, nor are
        # this pool's own or adopted ones.
        run.hosts = [slow, booted("t1", "r1c", 60.0), booted("t2", "r1a", 40.0, adopted=True)]
        self.assertIsNone(fp.Run.boot_slow(run, slow, 1400.0))
        # Over three times the median of the other pools' (60, 70, 80 s).
        run.hosts += [booted("t1", "r1a", 60.0), booted("t2", "r1a", 70.0), booted("t1", "r1b", 80.0)]
        self.assertEqual(fp.Run.boot_slow(run, slow, 1400.0), "its boot took 400 s, other pools' 70 s (their "
                                                              "median); skipping t1 in r1c for 10 min, unless "
                                                              "no other pool fits")
        self.assertEqual(run.slow, {("t1", "r1c"): 1400.0 + fp.POOL_BACKOFF})
        # A later skip stays; a boot within three times passes, and lifts
        # its pool's skip, but not another pool's.
        run.slow[("t1", "r1c")] = 9999.0
        fp.Run.boot_slow(run, slow, 1400.0)
        self.assertEqual(run.slow[("t1", "r1c")], 9999.0)
        run.slow[("t2", "r1b")] = 9999.0
        self.assertIsNone(fp.Run.boot_slow(run, booted("t1", "r1c", 210.0), 1400.0))
        self.assertEqual(run.slow, {("t2", "r1b"): 9999.0})
        # Nor one under a minute over the median, however many times it.
        fast = mock.Mock(hosts=[booted("t2", "r1a", 1.0), booted("t2", "r1b", 2.0)], slow={})
        self.assertIsNone(fp.Run.boot_slow(fast, booted("t1", "r1c", 61.5), 1400.0))
        self.assertIsNotNone(fp.Run.boot_slow(fast, booted("t1", "r1c", 62.0), 1400.0))
        # pick leaves the pool out while another fits; with none other (r1a
        # out of capacity), a slow boot beats none.
        pools = [fp.Pool("t1", "r1c", "s", fp.Spec(4, 4, 32, 1), 0.01, "r1"),
                 fp.Pool("t1", "r1a", "s", fp.Spec(4, 4, 32, 1), 0.02, "r1")]
        run = mock.Mock(hosts=[], backoff={}, slow={("t1", "r1c"): 2000.0}, pools=pools, boot_skips={},
                        regions={"r1": fp.Region("r1", "", {}, "", ("", ""), pools, budget=64)},
                        args=mock.Mock(max_vcpus=None), pinned=None)
        run.boot_skipped.return_value = False
        run.room.return_value, run.pool_cap.return_value = 64, 32
        self.assertEqual(fp.Run.pick(run, 4.0, 1999.0).zone, "r1a")
        self.assertEqual(fp.Run.pick(run, 4.0, 2000.0).zone, "r1c")
        run.backoff[("t1", "r1a")] = 3000.0
        self.assertEqual(fp.Run.pick(run, 4.0, 1999.0).zone, "r1c")
        run.boot_skipped.side_effect = lambda p, now: p.zone == "r1c"
        self.assertIsNone(fp.Run.pick(run, 4.0, 1999.0))

    def test_an_adopted_instances_boot_counts_for_and_against_nothing(self):
        fp = self.fp

        def ended(hid, adopted, error=None):
            h = fp.Host(hid, "t1", "r1a", fp.Spec(4, 4, 32, 1), 0.03, 0.0, region="r1", adopted=adopted,
                        state="adopting" if adopted else "booting")
            h.boot = cf.Future()
            if error:
                h.boot.set_exception(RuntimeError(error))
            else:
                h.boot.set_result(None)
            return h

        hosts = [ended("i-a", True), ended("i-b", True, "it's stopped"), ended("i-c", False)]
        run = mock.Mock(hosts=hosts)
        with contextlib.redirect_stdout(io.StringIO()):
            fp.Run.boots(run)
        run.boot_failed.assert_not_called()
        self.assertEqual([c.args[0].id for c in run.boot_passed.call_args_list], ["i-c"])
        self.assertEqual([c.args[0].id for c in run.boot_slow.call_args_list], ["i-c"])
        run.lose.assert_called_once_with(hosts[1], "bootstrap failed: it's stopped")
        self.assertEqual([h.state for h in hosts], ["ready", "adopting", "ready"])


class Uploads(unittest.TestCase):
    """A POST's connect and TLS handshake time out together within s3sign's
    CONNECT_S, whatever its transfer's timeout, which its transfer keeps,
    each address its host resolves to within its share of it; its TLS
    checks the server's certificate and name, and a connection reopened is
    TLS's again; the worker tries the upload again within its window."""

    def setUp(self):
        spec = importlib.util.spec_from_file_location("sim_farm_s3sign", FARM_PY.parent / "s3sign.py")
        self.s3sign = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.s3sign)
        self.file = Path(tempfile.mkdtemp(prefix="simlab-farm-post-")) / "t.parquet"
        self.addCleanup(lambda: (self.file.unlink(), self.file.parent.rmdir()))
        self.file.write_bytes(b"x")

    def test_a_handshake_that_stalls_times_out_within_connect_s(self):
        # A listener that takes the connection and never answers its hello.
        srv = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(srv.close)
        held = []
        threading.Thread(target=lambda: held.append(srv.accept()), daemon=True).start()
        self.addCleanup(lambda: [c.close() for c, _ in held])
        pol = {"url": f"https://127.0.0.1:{srv.getsockname()[1]}/", "prefix": "p/", "fields": {}}
        t0 = time.monotonic()
        with mock.patch.object(self.s3sign, "CONNECT_S", 0.3), self.assertRaises(TimeoutError):
            self.s3sign.post(pol, "p/t.parquet", self.file, timeout=600)
        # Well within the transfer's timeout, whatever the machine's load.
        self.assertLess(time.monotonic() - t0, 120)

    def serve(self, delay: float = 0, tls: ssl.SSLContext | None = None) -> tuple[int, list]:
        """A server on 127.0.0.1 that answers a POST 204, `delay` after it
        has it all, over `tls` if given: its port, and the bodies it had."""
        got = []

        class Answer(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                got.append(self.rfile.read(int(self.headers["Content-Length"])))
                time.sleep(delay)
                self.send_response(204)
                self.end_headers()

            def log_message(self, *args):
                pass

        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Answer)
        if tls is not None:
            srv.socket = tls.wrap_socket(srv.socket, server_side=True)
        srv.handle_error = lambda request, address: None  # a client that timed out or refused it has gone
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        return srv.server_address[1], got

    def test_the_transfer_keeps_its_own_timeout(self):
        # A server that answers a POST 0.6 s after it has it all: past
        # CONNECT_S, well within the transfer's timeout whatever the
        # machine's load, and past a shorter one.
        port, got = self.serve(0.6)
        pol = {"url": f"http://127.0.0.1:{port}/", "prefix": "p/", "fields": {"policy": "x"}}
        with mock.patch.object(self.s3sign, "CONNECT_S", 0.2):
            self.s3sign.post(pol, "p/t.parquet", self.file, timeout=60)
            self.assertEqual(len(got), 1)
            self.assertIn(b'name="key"\r\n\r\np/t.parquet\r\n', got[0])
            with self.assertRaises(TimeoutError):
                self.s3sign.post(pol, "p/t.parquet", self.file, timeout=0.3)

    def test_a_dead_address_leaves_the_rest_their_share(self):
        # The host resolves to addresses that drop the connect's packets
        # ("dead"), refuse it at once ("refused"), or are the server's
        # ("live"), on a clock a dropped connect runs on by its timeout: a
        # POST connecting within `within` (CONNECT_S), and each connect's
        # timeout, in turn.
        port, got = self.serve()
        clock, tried, kinds = [0.0], [], {}

        class Sock(socket.socket):
            def connect(self, addr):
                tried.append(self.gettimeout())
                if kinds[addr] == "dead":
                    clock[0] += self.gettimeout()
                    raise TimeoutError("timed out")
                if kinds[addr] == "refused":
                    raise ConnectionRefusedError(111, "Connection refused")
                return super().connect(addr)

        def post(within, *ks):
            addrs = [("127.0.0.1", port) if k == "live" else (f"192.0.2.{i + 1}", 443) for i, k in enumerate(ks)]
            kinds.clear()
            kinds.update(zip(addrs, ks))
            clock[0] = 0.0
            tried.clear()
            infos = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", a) for a in addrs]
            net = SimpleNamespace(getaddrinfo=lambda *a, **k: infos, socket=Sock, SOCK_STREAM=socket.SOCK_STREAM,
                                  IPPROTO_TCP=socket.IPPROTO_TCP, TCP_NODELAY=socket.TCP_NODELAY)
            pol = {"url": f"http://127.0.0.1:{port}/", "prefix": "p/", "fields": {}}
            with (mock.patch.object(self.s3sign, "CONNECT_S", within), mock.patch.object(self.s3sign, "socket", net),
                  mock.patch.object(self.s3sign, "time", SimpleNamespace(monotonic=lambda: clock[0]))):
                self.s3sign.post(pol, "p/t.parquet", self.file, timeout=60)
            return tried

        # Two dead before the server's: each connect has a third, and the
        # POST goes through.
        self.assertEqual(post(6, "dead", "dead", "live"), [2, 2, 2])
        self.assertEqual(len(got), 1)
        # A refused one passes its third on to those after it.
        self.assertEqual(post(6, "refused", "dead", "live"), [2, 3, 3])
        self.assertEqual(len(got), 2)
        # Every one dead: each has its third, and the connect fails at
        # CONNECT_S.
        with self.assertRaises(TimeoutError):
            post(6, "dead", "dead", "dead")
        self.assertEqual((tried, clock[0]), ([2, 2, 2], 6))
        # Eight with too little for each to have CONNECT_TRY_S: the first
        # it reaches have it, the last it reaches what's left, and the
        # connect fails at CONNECT_S.
        with mock.patch.object(self.s3sign, "CONNECT_TRY_S", 1.0), self.assertRaises(TimeoutError):
            post(2.5, *["dead"] * 8)
        self.assertEqual((tried, clock[0]), ([1, 1, 0.5], 2.5))
        self.assertEqual(len(got), 2)

    @unittest.skipUnless(shutil.which("openssl"), "no openssl to make a certificate")
    def test_tls_checks_the_certificate_and_name_and_reopens_as_tls(self):
        # A self-signed certificate for 127.0.0.1, and a server with it.
        tmp = Path(tempfile.mkdtemp(prefix="simlab-farm-tls-"))
        self.addCleanup(shutil.rmtree, tmp)
        cert, key = tmp / "cert.pem", tmp / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                        "-nodes", "-days", "1", "-subj", "/CN=127.0.0.1", "-keyout", str(key), "-out", str(cert),
                        "-addext", "subjectAltName=IP:127.0.0.1",
                        "-addext", "keyUsage=critical,digitalSignature,keyCertSign",
                        "-addext", "extendedKeyUsage=serverAuth"],
                       check=True, capture_output=True)
        server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.load_cert_chain(cert, key)
        port, got = self.serve(tls=server)
        made = ssl.create_default_context

        def trusting():
            ctx = made()
            ctx.load_verify_locations(cert)
            return ctx

        def post(host):
            pol = {"url": f"https://{host}:{port}/", "prefix": "p/", "fields": {}}
            self.s3sign.post(pol, "p/t.parquet", self.file, timeout=60)

        # Untrusted, and trusted under another name: refused, unsent.
        with self.assertRaises(ssl.SSLCertVerificationError):
            post("127.0.0.1")
        with mock.patch.object(ssl, "create_default_context", trusting):
            with self.assertRaises(ssl.SSLCertVerificationError):
                post("localhost")
            post("127.0.0.1")
            self.assertEqual(len(got), 1)

            # The connection, closed and opened again, is TLS's, with its
            # transfer's timeout and Nagle's algorithm off, and so is one
            # that opens for a request.
            conn = self.s3sign.HTTPSConnection(f"127.0.0.1:{port}", 2, 7)
            self.addCleanup(conn.close)
            for _ in range(2):
                conn.connect()
                self.assertIsInstance(conn.sock, ssl.SSLSocket)
                self.assertEqual(conn.sock.gettimeout(), 7)
                self.assertTrue(conn.sock.getsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY))
                conn.close()
            conn.request("POST", "/", body=b"x")
            self.assertIsInstance(conn.sock, ssl.SSLSocket)
            self.assertEqual(conn.getresponse().status, 204)
            self.assertEqual(got[1:], [b"x"])

    def test_an_upload_that_times_out_is_tried_again_within_its_window(self):
        spec = importlib.util.spec_from_file_location("sim_farm_worker_up", FARM_PY.parent / "worker.py")
        worker = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(worker)
        tries = []

        def post(pol, key, path, timeout):
            tries.append(timeout)
            if len(tries) == 1:
                raise TimeoutError("_ssl.c:1063: The handshake operation timed out")

        stub = mock.Mock(post=post, body_size=lambda pol, key, path: 10)
        counted = []
        sink = worker.Sink({"data": {"prefix": "d/"}}, "r", "i", lambda *a: counted.append(a))
        with mock.patch.object(worker, "s3sign", lambda: stub), mock.patch.object(worker, "UPLOAD_RETRIES", (0.01,)):
            sink.post(0, {"prefix": "d/"}, "d/0/t.parquet", self.file, time.time() + 30)
        self.assertEqual(len(tries), 2)
        self.assertTrue(all(t <= 30 for t in tries))
        self.assertEqual(counted, [(0, 1, 10, 0), (0, 1, 10, 0), (0, 0, 0, 1)])


class AwsRetries(unittest.TestCase):
    """farm.py's aws, and its launch, over a stand-in CLI (subprocess.run):
    its answers in turn, each try's argv kept; and Run.scale over a launch
    that failed unanswered past its tries."""

    LAUNCH = ("ec2", "run-instances", "--count", "1", "--client-token", "t0")
    DESCRIBE = ("ec2", "describe-instances", "--filters", "Name=tag:strims-sim-farm,Values=r")
    TIMEOUT = 'aws: [ERROR]: Connect timeout on endpoint URL: "https://ec2.eu-north-1.amazonaws.com/"'
    THROTTLED = ("An error occurred (RequestLimitExceeded) when calling the RunInstances operation: "
                 "Request limit exceeded.")
    DENIED = ("aws: [ERROR]: An error occurred (UnauthorizedOperation) when calling the RunInstances "
              "operation: You are not authorized to perform this operation.")
    POOL = fp.Pool("r7a.xlarge", "eu-north-1a", "subnet-1", fp.Spec(4, 4, 32, 1), 0.03, "eu-north-1")
    REGION = fp.Region("eu-north-1", "key", {"eu-north-1a": "subnet-1"}, "sg-1", ("ami-1", "/dev/sda1"), [POOL])

    def call(self, *answers: tuple[int, str, str], args: tuple[str, ...] = LAUNCH, fn=None):
        """`fn` (an aws call of `args`) over the CLI answering `answers`:
        its result or AwsError, each try's argv, and what it logged."""
        tries, said = [], []
        left = list(answers)

        def run(argv, **kw):
            tries.append(list(argv))
            code, out, err = left.pop(0)
            return subprocess.CompletedProcess(argv, code, out, err)

        with mock.patch.object(fp.subprocess, "run", run), mock.patch.object(fp, "AWS_RETRIES", (0, 0, 0)), \
                mock.patch.object(fp, "log", said.append):
            try:
                got = fn() if fn else fp.aws("eu-north-1", *args)
            except fp.AwsError as e:
                got = e
        self.assertEqual(left, [], "answers left over")
        return got, tries, said

    def launch(self, *answers: tuple[int, str, str]):
        return self.call(*answers, fn=lambda: fp.launch("r", self.POOL, self.REGION, Path("user-data.sh")))

    def test_transient_then_through(self):
        got, tries, said = self.call((255, "", self.TIMEOUT), (0, '{"Instances": [{"InstanceId": "i-1"}]}', ""))
        self.assertEqual(got, {"Instances": [{"InstanceId": "i-1"}]})
        self.assertEqual(len(tries), 2)
        self.assertEqual(tries[0], tries[1])
        self.assertIn("t0", tries[1])
        # The CLI connects within AWS_CONNECT_S, and an EC2 call reads
        # within AWS_READ_S.
        self.assertEqual(tries[0][-4:], ["--cli-read-timeout", "20", "--cli-connect-timeout", "10"])
        self.assertEqual(len(said), 1)
        self.assertIn("Connect timeout", said[0])
        self.assertIn("try 2 of 4", said[0])

    def test_throttled_then_through(self):
        err = self.THROTTLED.replace("RunInstances", "DescribeInstances")
        got, tries, _ = self.call((254, "", err), (0, "{}", ""), args=self.DESCRIBE)
        self.assertEqual((got, len(tries)), ({}, 2))

    def test_launch_throttled_at_once(self):
        # Run.scale backs the region off (THROTTLE_ERRORS), so the launch
        # doesn't ask again; with no try unanswered, nothing is looked for.
        got, tries, said = self.launch((254, "", self.THROTTLED))
        self.assertIsInstance(got, fp.AwsError)
        self.assertEqual((got.code, got.unanswered, len(tries), said), ("RequestLimitExceeded", False, 1, []))
        # An earlier attempt of the CLI's may have gone through unanswered,
        # the throttle its last: the failure carries its client token, for
        # the budget readings to look for (Run.take_lost). So does a
        # service-side error; a final answer launched nothing.
        self.assertEqual(got.token, tries[0][tries[0].index("--client-token") + 1])
        unavailable = self.THROTTLED.replace("RequestLimitExceeded", "Unavailable")
        got, tries, _ = self.launch(*[(254, "", unavailable)] * 4)
        self.assertEqual((got.code, got.token), ("Unavailable", tries[0][tries[0].index("--client-token") + 1]))
        no_room = self.THROTTLED.replace("RequestLimitExceeded", "InsufficientInstanceCapacity")
        got, tries, _ = self.launch((254, "", no_room))
        self.assertEqual((got.code, got.token, len(tries)), ("InsufficientInstanceCapacity", None, 1))

    def test_launch_unanswered_then_failed_keeps_what_it_launched(self):
        # The first try launched, its answer lost; the second is throttled.
        # The client token's instance is kept, as a launched one.
        found = json.dumps({"Reservations": [{"Instances": [
            {"InstanceId": "i-gone", "State": {"Name": "terminated"}},
            {"InstanceId": "i-1", "State": {"Name": "pending"}},
        ]}]})
        got, tries, said = self.launch((255, "", self.TIMEOUT), (254, "", self.THROTTLED), (0, found, ""))
        self.assertEqual(got, "i-1")
        token = tries[0][tries[0].index("--client-token") + 1]
        self.assertEqual(tries[0], tries[1])
        self.assertEqual(tries[2][1:3], ["ec2", "describe-instances"])
        self.assertIn(f"Name=client-token,Values={token}", tries[2])
        self.assertIn("then RequestLimitExceeded, launched i-1 (its client token); keeping it", said[-1])
        # None found: the launch fails with its last answer, and its token
        # for the budget readings (the describe lags).
        got, tries, _ = self.launch((255, "", self.TIMEOUT), (254, "", self.THROTTLED), (0, '{"Reservations": []}', ""))
        self.assertIsInstance(got, fp.AwsError)
        self.assertEqual((got.code, got.unanswered, len(tries)), ("RequestLimitExceeded", True, 3))
        self.assertEqual(got.token, tries[0][tries[0].index("--client-token") + 1])
        # Its describe failing too: the same, said.
        denied = self.DENIED.replace("RunInstances", "DescribeInstances")
        got, tries, said = self.launch((255, "", self.TIMEOUT), (254, "", self.THROTTLED), (254, "", denied))
        self.assertEqual((got.code, len(tries)), ("RequestLimitExceeded", 3))
        self.assertEqual(got.token, tries[0][tries[0].index("--client-token") + 1])
        self.assertIn("finding what its client token launched: UnauthorizedOperation", said[-1])
        # Its describe unanswered: one try, not aws_cli's four, as the tag
        # sweep covers a miss.
        got, tries, said = self.launch((255, "", self.TIMEOUT), (254, "", self.THROTTLED), (255, "", self.TIMEOUT))
        self.assertEqual((got.code, len(tries)), ("RequestLimitExceeded", 3))
        self.assertEqual(got.token, tries[0][tries[0].index("--client-token") + 1])
        self.assertIn("finding what its client token launched: no answer", said[-1])

    def test_transient_gives_out(self):
        got, tries, said = self.call(*[(255, "", self.TIMEOUT)] * 4)
        self.assertIsInstance(got, fp.AwsError)
        self.assertEqual((got.code, got.unanswered), ("", True))
        self.assertEqual((len(tries), len(said)), (4, 3))

    def test_scale_backs_off_a_launch_past_its_tries(self):
        # A launch unanswered past aws_cli's tries (an outage), which held
        # the tick 8 minutes: its region waits POOL_BACKOFF from the
        # failure, not from the tick's start, and the run goes on. A
        # throttle waits THROTTLE_BACKOFF from it. Any other failure without
        # a code still stops the run.
        tries_s = 480.0
        clock = [1000.0]
        fails = []

        def launch(*_):
            clock[0] += tries_s
            raise fails[-1]

        def scale(err: Exception):
            fails.append(err)
            clock[0] = 1000.0
            run = mock.MagicMock(
                hosts=[], testbed=None, queue=collections.deque([fp.Item(mock.Mock(id="j1"))]), waiting={},
                done=set(), launches_held=False, pools=[self.POOL], regions={self.REGION.name: self.REGION},
                backoff={}, launcher=cf.ThreadPoolExecutor(1),
            )
            self.addCleanup(run.launcher.shutdown)
            run.boots_held.return_value = None
            run.wanted.return_value = 4.0
            run.pick.side_effect = [self.POOL, None]
            run.take_lost.return_value = 0.0
            said = []
            with mock.patch.object(fp, "launch", launch), mock.patch.object(fp, "record_region"), \
                    mock.patch.object(fp.time, "time", lambda: clock[0]), mock.patch.object(fp, "log", said.append):
                fp.Run.scale(run, 1000.0)
            return run, said

        run, said = scale(fp.AwsError("", self.TIMEOUT, unanswered=True))
        self.assertEqual(run.hosts, [])
        self.assertEqual(run.backoff, {self.POOL.key: 1000.0 + tries_s + fp.POOL_BACKOFF})
        self.assertGreater(run.backoff[self.POOL.key], clock[0])
        self.assertEqual(said, [f"eu-north-1: no answer; no launches there for {fp.POOL_BACKOFF} s"])
        run, said = scale(fp.AwsError("RequestLimitExceeded", self.THROTTLED))
        self.assertEqual(run.backoff, {self.POOL.key: 1000.0 + tries_s + fp.THROTTLE_BACKOFF})
        self.assertEqual(said, [f"eu-north-1: RequestLimitExceeded; no launches there for {fp.THROTTLE_BACKOFF} s"])
        with self.assertRaises(fp.AwsError):
            scale(fp.AwsError("", "Unable to locate credentials."))

    def lost_run(self, clock, budgets=("eu-north-1",)):
        """A Run over a stand-in AWS, for its lost launches: one job queued,
        wanting 4 slots, its regions `budgets` (the first REGION's pools),
        each budget read for real (read_budgets, take_lost) from a quota of
        64 vCPUs and the spot instances `listing` holds (an exception
        fails the describe), terminations kept. The run, its listing, the
        terminations, and the regions each reading asked."""
        regions = {name: fp.Region(name, "key", {}, "sg-1", ("ami-1", "/dev/sda1"),
                                   [self.POOL] if name == self.REGION.name else [], budget=16)
                   for name in budgets}
        run = mock.MagicMock(
            hosts=[], testbed=None, queue=collections.deque([fp.Item(mock.Mock(id="j1"))]), waiting={},
            done=set(), launches_held=False, pools=[self.POOL], regions=regions, backoff={}, last_stuck=0.0,
            launcher=cf.ThreadPoolExecutor(1), args=argparse.Namespace(max_region_vcpus=None, max_vcpus=None),
        )
        self.addCleanup(run.launcher.shutdown)
        run.boots_held.return_value = None
        run.boot_skipped.return_value = False
        run.wanted.return_value = 4.0
        run.pick.return_value = None
        for name in ("read_budgets", "take_lost", "live_vcpus", "room", "pool_cap"):
            setattr(run, name, functools.partial(getattr(fp.Run, name), run))
        other = {"InstanceId": "i-x", "ClientToken": "", "State": {"Name": "running"},
                 "CpuOptions": {"CoreCount": 2, "ThreadsPerCore": 2}}
        listing, gone, asked = [[other]], [], []

        def aws(region, *args, **kw):
            if args[0] == "service-quotas":
                return {"Quota": {"Value": 64.0}}
            if args[1] == "terminate-instances":
                gone.extend(args[3:])
                return {}
            asked.append((clock[0], region))
            if isinstance(listing[0], Exception):
                raise listing[0]
            return {"Reservations": [{"Instances": listing[0]}]}

        for obj, name, value in ((fp, "aws", aws), (fp, "record_region", lambda r: None),
                                 (fp.time, "time", lambda: clock[0])):
            p = mock.patch.object(obj, name, value)
            p.start()
            self.addCleanup(p.stop)
        return run, listing, gone, asked

    def orphan(self, token, state="pending"):
        return {"InstanceId": f"i-{token}", "ClientToken": token, "State": {"Name": state},
                "CpuOptions": {"CoreCount": 2, "ThreadsPerCore": 2}, "LaunchTime": "1970-01-01T00:16:40+00:00"}

    def test_a_lost_launchs_instance_is_adopted_when_a_later_budget_reading_finds_it(self):
        # Case 2: a launch throttled, an earlier attempt of its CLI's maybe
        # through unanswered; its token is kept. Case 1: the describe lags,
        # so the next reading misses it, and the one after finds it, which
        # the run, still wanting capacity, adopts as a launched instance
        # (Host.found) in the deficit's place: nothing is launched then.
        clock = [1000.0]
        run, listing, gone, asked = self.lost_run(clock)
        r = run.regions[self.REGION.name]
        err = fp.AwsError("RequestLimitExceeded", self.THROTTLED)
        err.token = "tk1"
        launch = mock.Mock(side_effect=err)
        run.pick.side_effect = [self.POOL] + [None] * 10
        said = []
        with mock.patch.object(fp, "launch", launch), mock.patch.object(fp, "log", said.append):
            fp.Run.scale(run, clock[0])
            self.assertEqual((launch.call_count, run.hosts), (1, []))
            self.assertEqual(r.lost, {"tk1": (self.POOL, 1000.0)})
            for t in (1060.0, 1120.0):  # not due; due, and the describe lags
                clock[0] = t
                fp.Run.scale(run, t)
            self.assertEqual((asked, r.budget), ([(1000.0, r.name), (1120.0, r.name)], 60))
            self.assertIn("tk1", r.lost)
            picked = run.pick.call_count
            clock[0] = 1240.0
            listing[0] = [listing[0][0], self.orphan("tk1")]
            fp.Run.scale(run, 1240.0)
        self.assertEqual(r.lost, {})
        [h] = run.hosts
        self.assertEqual((h.id, h.type, h.zone, h.region, h.state, h.found, h.adopted, h.launched),
                         ("i-tk1", self.POOL.type, self.POOL.zone, r.name, "booting", True, False, 1000.0))
        run.start_boot.assert_called_once_with(h)
        # The run's own: not in the budget's other instances.
        self.assertEqual((r.budget, run.pick.call_count, launch.call_count, gone), (60, picked, 1, []))
        self.assertIn("eu-north-1: a lost launch made i-tk1 (r7a.xlarge in eu-north-1a), found by its client "
                      "token; keeping it", said)
        # Its boot's time holds the wait: none is taken from it.
        h.ready_at = 1300.0
        self.assertIsNone(h.boot_s())

    def test_a_lost_launchs_instance_the_run_no_longer_wants_is_terminated(self):
        # Nothing queued: only the regions holding tokens are read, and
        # the instance found is terminated, its vCPUs counting against the
        # budget until the next reading. One shutting down already is
        # dropped.
        clock = [1120.0]
        run, listing, gone, asked = self.lost_run(clock, budgets=("eu-north-1", "eu-west-1"))
        r = run.regions[self.REGION.name]
        run.queue.clear()
        r.lost = {"tk2": (self.POOL, 1000.0), "tk3": (self.POOL, 1000.0)}
        listing[0] = [listing[0][0], self.orphan("tk2", "running"), self.orphan("tk3", "shutting-down")]
        said = []
        with mock.patch.object(fp, "log", said.append):
            fp.Run.scale(run, clock[0])
            run.launcher.shutdown(wait=True)
        self.assertEqual((gone, run.hosts, r.lost, asked), (["i-tk2"], [], {}, [(1120.0, r.name)]))
        # 64 less i-x's 4 and i-tk3's 4, less i-tk2's 4 terminated.
        self.assertEqual((r.budget, run.regions["eu-west-1"].budget), (52, 16))
        self.assertIn("terminating i-tk2: a lost launch made it (r7a.xlarge in eu-north-1a), and the run "
                      "wants no more", said)
        self.assertIn("eu-north-1: a lost launch made i-tk3 (r7a.xlarge in eu-north-1a), shutting-down "
                      "already", said)
        run.start_boot.assert_not_called()

    def test_a_lost_launchs_instance_without_room_for_it_or_while_launches_are_held_is_terminated(self):
        # The run wants capacity, but the instance found fits no launch:
        # past --max-vcpus, then past its pool's share of the region (half
        # its 60 vCPUs, 28 of them up there), then in a pool failed boots
        # skip. Then launches held for failed boots, an instance up and
        # more jobs queued than it runs: take_lost wants none, and
        # terminates what it finds.
        for case in ("max_vcpus", "pool_cap", "boot_skipped", "held"):
            clock = [1120.0]
            run, listing, gone, asked = self.lost_run(clock)
            r = run.regions[self.REGION.name]
            r.lost = {"tk6": (self.POOL, 1000.0)}
            listing[0] = [listing[0][0], self.orphan("tk6", "running")]
            if case == "max_vcpus":
                run.args.max_vcpus = 2
            elif case == "pool_cap":
                run.hosts = [fp.Host(f"i-{k}", self.POOL.type, self.POOL.zone, self.POOL.spec, 0.03, 0.0,
                                     region=r.name, state="ready") for k in range(7)]
                run.queue.extend(fp.Item(mock.Mock(id=f"j{k}")) for k in range(2, 40))
            elif case == "boot_skipped":
                run.boot_skipped.side_effect = lambda p, now: p == self.POOL
            else:
                run.hosts = [fp.Host("i-up", self.POOL.type, self.POOL.zone, self.POOL.spec, 0.03, 0.0,
                                     region=r.name, state="ready")]
                run.queue.extend(fp.Item(mock.Mock(id=f"j{k}")) for k in range(2, 10))
                run.boots_held.return_value = "boots failed in 3 pools since one last passed, skipping all 3"
                run.launches_held = True
            hosts = list(run.hosts)
            said = []
            with mock.patch.object(fp, "log", said.append):
                fp.Run.scale(run, clock[0])
                run.launcher.shutdown(wait=True)
            self.assertEqual((gone, run.hosts, r.lost), (["i-tk6"], hosts, {}), case)
            why = {"held": "the run holds its launches for failed boots",
                   "boot_skipped": "failed boots skip its pool"}.get(case, "the run has no room for it")
            self.assertIn(f"terminating i-tk6: a lost launch made it (r7a.xlarge in eu-north-1a), and {why}", said)
            run.start_boot.assert_not_called()

    def test_a_lost_launchs_token_ages_out_after_lost_launch_s_of_readings(self):
        # A reading begun under LOST_LAUNCH_S after the failure keeps a
        # token it misses; a failed one ages nothing, however late; the
        # first that misses it LOST_LAUNCH_S after drops it.
        clock = [1000.0 + fp.LOST_LAUNCH_S - 1]
        run, listing, gone, asked = self.lost_run(clock)
        r = run.regions[self.REGION.name]
        r.lost = {"tk4": (self.POOL, 1000.0)}
        said = []
        with mock.patch.object(fp, "log", said.append):
            fp.Run.scale(run, clock[0])
            self.assertIn("tk4", r.lost)
            listing[0] = fp.AwsError("", self.TIMEOUT, unanswered=True)
            clock[0] += fp.BUDGET_REFRESH
            fp.Run.scale(run, clock[0])
            self.assertIn("tk4", r.lost)
            listing[0] = [self.orphan("tk5")]
            clock[0] += fp.BUDGET_REFRESH
            fp.Run.scale(run, clock[0])
        self.assertEqual((r.lost, run.hosts, gone, len(asked)), ({}, [], [], 3))
        self.assertIn("eu-north-1: no instance of a lost launch's client token 10 min after it failed "
                      "(r7a.xlarge in eu-north-1a); looking no more", said)

    def test_ensure_key_takes_its_duplicate_as_imported(self):
        # The import's first try went through unanswered; the second finds
        # the key pair it made.
        missing = ("An error occurred (InvalidKeyPair.NotFound) when calling the DescribeKeyPairs operation: "
                   "The key pair 'strims-sim-farm-id' does not exist")
        dup = ("An error occurred (InvalidKeyPair.Duplicate) when calling the ImportKeyPair operation: "
               "The keypair already exists")
        got, tries, said = self.call((254, "", missing), (255, "", self.TIMEOUT), (254, "", dup),
                                     fn=lambda: fp.ensure_key("eu-north-1", Path("/keys/id")))
        self.assertEqual(got, f"{fp.TAG}-id")
        self.assertEqual([t[1:3] for t in tries],
                         [["ec2", "describe-key-pairs"], ["ec2", "import-key-pair"], ["ec2", "import-key-pair"]])
        self.assertEqual(said[-1], f"eu-north-1: imported /keys/id.pub as the key pair {fp.TAG}-id")

    def test_ensure_sg_takes_its_duplicate_as_created(self):
        # The create's first try went through unanswered; the second's
        # Duplicate describes the group again, after 5 s where the describe
        # lags the create, and admits SSH to the group it finds.
        dup = ("An error occurred (InvalidGroup.Duplicate) when calling the CreateSecurityGroup operation: "
               "The security group 'strims-sim-farm' already exists for VPC 'vpc-1'")
        none = (0, '{"SecurityGroups": []}', "")
        found = (0, json.dumps({"SecurityGroups": [{"GroupId": "sg-9", "IpPermissions": []}]}), "")
        sleeps = []
        with mock.patch.object(fp.time, "sleep", sleeps.append):
            got, tries, said = self.call(none, (255, "", self.TIMEOUT), (254, "", dup), none, found, (0, "{}", ""),
                                         fn=lambda: fp.ensure_sg("eu-north-1", "vpc-1", "192.0.2.1/32"))
        self.assertEqual(got, "sg-9")
        self.assertEqual([t[2] for t in tries], ["describe-security-groups", "create-security-group",
                                                 "create-security-group", "describe-security-groups",
                                                 "describe-security-groups", "authorize-security-group-ingress"])
        self.assertIn("sg-9", tries[-1])
        self.assertEqual(sleeps, [0, 5])
        self.assertIn(f"eu-north-1: created the security group {fp.TAG} (sg-9)", said)
        # No describe finds it: said, not taken as made.
        def sg():
            try:
                return fp.ensure_sg("eu-north-1", "vpc-1", "192.0.2.1/32")
            except RuntimeError as e:
                return e

        with mock.patch.object(fp.time, "sleep"):
            got, _, _ = self.call(none, (254, "", dup), none, none, fn=sg)
        self.assertIsInstance(got, RuntimeError)
        self.assertIn("exists (InvalidGroup.Duplicate)", str(got))

    def test_s3_calls_connect_within_their_timeout_and_read_as_the_cli_does(self):
        # S3's transfers read for the CLI's 60 s: no --cli-read-timeout.
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "bin-a").write_bytes(b"a")
            bins = fp.Binaries("bucket", "eu-north-1", lambda **_: None)
            with mock.patch.object(fp, "BIN", Path(d)):
                _, tries, _ = self.call(
                    (254, "", "An error occurred (404) when calling the HeadObject operation: Not Found"),
                    (0, "", ""), (0, "https://signed\n", ""),
                    fn=lambda: (bins.upload(["bin-a"]), bins.fetch(["bin-a"])))
            _, more, _ = self.call(
                (254, "", "An error occurred (NoSuchKey) when calling the GetObject operation"),
                fn=lambda: fp.manifest_at("s3://bucket/sim-data/x/", "eu-north-1", fp.S3Use()))
        tries += more
        self.assertEqual([t[1:3] for t in tries], [["s3api", "head-object"], ["s3", "cp"], ["s3", "presign"],
                                                   ["s3api", "get-object"]])
        for t in tries:
            self.assertEqual(t[-2:], ["--cli-connect-timeout", str(fp.AWS_CONNECT_S)], t)
            self.assertNotIn("--cli-read-timeout", t)

    def test_denied_at_once(self):
        for err in (self.DENIED,
                    "An error occurred (403) when calling the HeadObject operation: Forbidden",
                    "An error occurred (AccessDenied) when calling the GetServiceQuota operation: denied"):
            got, tries, said = self.call((254, "", err))
            self.assertIsInstance(got, fp.AwsError)
            self.assertEqual(got.code, fp.aws_code(err))
            self.assertEqual((len(tries), said), (1, []))

    def test_transient(self):
        for err, transient in [
            (self.TIMEOUT, True),
            ('Read timeout on endpoint URL: "https://ec2.us-west-2.amazonaws.com/"', True),
            ('Could not connect to the endpoint URL: "https://ec2.us-west-2.amazonaws.com/"', True),
            ("Connection was closed before we received a valid response from endpoint URL", True),
            ("An error occurred (Throttling) when calling the DescribeInstances operation", True),
            ("An error occurred (SlowDown) when calling the PutObject operation", True),
            ("An error occurred (InternalError) when calling the RunInstances operation", True),
            ("An error occurred (503) when calling the HeadObject operation: Service Unavailable", True),
            ("An error occurred (ServiceException) when calling the GetServiceQuota operation", True),
            ("An error occurred (InternalServerException) when calling the GetServiceQuota operation", True),
            ("aws: [ERROR]: SSL validation failed for https://ec2.eu-north-1.amazonaws.com/ EOF occurred in "
             "violation of protocol (_ssl.c:1006)", True),
            ("aws: [ERROR]: SSL validation failed for https://s3.eu-north-1.amazonaws.com/ [SSL: "
             "UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of protocol (_ssl.c:1032)", True),
            ("aws: [ERROR]: SSL validation failed for https://ec2.eu-north-1.amazonaws.com/ [Errno 104] "
             "Connection reset by peer", True),
            ("aws: [ERROR]: SSL validation failed for https://ec2.eu-north-1.amazonaws.com/ [SSL: "
             "CERTIFICATE_VERIFY_FAILED] certificate verify failed: unable to get local issuer certificate "
             "(_ssl.c:1032)", False),
            ("An error occurred (InsufficientInstanceCapacity) when calling the RunInstances operation", False),
            ("An error occurred (InvalidKeyPair.NotFound) when calling the DescribeKeyPairs operation", False),
            ("An error occurred (404) when calling the HeadObject operation: Not Found", False),
            ("An error occurred (ExpiredToken) when calling the DescribeInstances operation", False),
            ("Unable to locate credentials. You can configure credentials by running \"aws configure\".", False),
        ]:
            self.assertEqual(fp.aws_transient(err), transient, err)


if __name__ == "__main__":
    unittest.main()
