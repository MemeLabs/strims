#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Relay load runs on cloud hosts: strims-relayload against a relay on a
bare VM, the hosts made and deleted through cloudctl.

  cloud.py quote   [-p hetzner] [--plan cx33,cpx32] [--gen-plan ccx33]
                   [--location L] [--profiles N] [--run-minutes M]
  cloud.py run     the quote's flags, plus --profile P (repeatable: a spec or
                   a file under hack/relayload/profiles) [--bin-dir DIR]
                   [--keep] [--ingest] --yes
  cloud.py cleanup [-p hetzner] [--yes]

quote prices the relay plan (the first of --plan orderable where the
generator's plan is too, at --location or the cheapest such location) and
the generator's over the session's wall time. run makes both hosts
(ubuntu-26.04, the binaries' own glibc), copies strims-svc and
strims-relayload from --bin-dir (default target/release), runs each profile
in turn against a fresh relay, copies the runs back and deletes the hosts,
whatever happened. Its files go under target/relayload/<stamp>/: the run
key, the certificates, each profile's log and runs/, which
`simdb.py relayload <dir>/runs` ingests (--ingest does it). cleanup deletes
every host labelled strims.gg/bench=relayload. Hetzner bills a stopped
server, so a host's own shutdown timer caps its work, not its bill.

The hosts take a durable key (~/.strims/relayload/id_ed25519, made once;
Hetzner keeps one key resource for it) and the run's own key, which the
generator uses to start the relay, tunnel its API and read its samples.
"""

import argparse
import json
import shlex
import subprocess
import sys
import time
from datetime import UTC, datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
LABEL = "strims.gg/bench=relayload"
IMAGE = "ubuntu-26.04"
KEY = Path.home() / ".strims" / "relayload" / "id_ed25519"
REMOTE = "/opt/relayload"
SETUP_MINUTES = 15
RELAY_PORT = 443
API_PORT = 8083
TUNNEL_PORT = 18083
# The run's own end before its timeout: time to stop and write its tables.
FINISH_SECONDS = 60


def cloudctl(*args):
    """cloudctl's JSON output for `args`, built into target/relayload."""
    exe = ROOT / "target" / "relayload" / "cloudctl"
    if not exe.exists():
        exe.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["go", "build", "-o", str(exe), "./infra/cmd/cloudctl"], cwd=ROOT, check=True)
    out = subprocess.run([str(exe), "--json", *args], cwd=ROOT, check=True, capture_output=True, text=True)
    return json.loads(out.stdout) if out.stdout.strip() else None


def market(provider):
    """(plans {id: plan}, hourly {(plan, loc): USD}, orderable {(plan, loc)})."""
    cat = cloudctl("-p", provider, "catalog")[provider]
    avail = cloudctl("-p", provider, "availability")[provider]
    plans = {p["ID"]: p for p in cat["Plans"]}
    hourly = {}
    for o in cat["Offers"]:
        for t in o["Terms"]:
            if t["Name"] == "hourly":
                hourly[(o["Plan"], o["Location"])] = t["Rate"]["Amount"]
    orderable = {(o["Plan"], o["Location"]) for o in avail["Orderable"]}
    return plans, hourly, orderable


def choose(a):
    """The session's hosts: {relay, gen, location, plans, hourly}."""
    plans, hourly, orderable = market(a.provider)
    gen = a.gen_plan
    for relay in a.plan.split(","):
        locs = [loc for (p, loc) in orderable if p == relay and (gen, loc) in orderable]
        if a.location:
            locs = [loc for loc in locs if loc == a.location]
        locs = [loc for loc in locs if (relay, loc) in hourly and (gen, loc) in hourly]
        if locs:
            loc = min(locs, key=lambda loc: (hourly[(relay, loc)] + hourly[(gen, loc)], loc))
            return {"relay": relay, "gen": gen, "location": loc, "plans": plans, "hourly": hourly}
    sys.exit(f"none of {a.plan} is orderable beside {gen}" + (f" at {a.location}" if a.location else ""))


def quote(a, pick=None):
    pick = pick or choose(a)
    loc, hours = pick["location"], (a.profiles * a.run_minutes + SETUP_MINUTES) / 60
    total = 0.0
    for role in ("relay", "gen"):
        plan = pick[role]
        rate = pick["hourly"][(plan, loc)]
        cpus = pick["plans"][plan]["CPUs"]
        total += rate * max(hours, 1)
        print(f"{role:5} {a.provider}/{plan}@{loc}  {cpus} CPUs  ${rate:.4f}/h")
    print(f"session ~{hours:.2f} h ({a.profiles} profiles x {a.run_minutes} min + {SETUP_MINUTES} min setup), "
          f"billed hourly: ~${total:.2f}")
    return pick


class Host:
    """A session host over ssh with the durable key."""

    def __init__(self, role, node, known):
        self.role, self.node = role, node
        self.ip = node["IPv4"][0]
        self.base = ["-i", str(KEY), "-o", "BatchMode=yes", "-o", "ConnectTimeout=10",
                     "-o", "StrictHostKeyChecking=accept-new", "-o", f"UserKnownHostsFile={known}"]

    def ssh(self, cmd, log=None, check=True, timeout=None):
        argv = ["ssh", *self.base, f"root@{self.ip}", cmd]
        if log is None:
            return subprocess.run(argv, check=check, timeout=timeout, capture_output=True, text=True)
        with open(log, "a") as f:
            return subprocess.run(argv, check=check, timeout=timeout, stdout=f, stderr=subprocess.STDOUT)

    def put(self, src, dst):
        subprocess.run(["scp", "-q", "-r", *self.base, *map(str, src), f"root@{self.ip}:{dst}"], check=True)

    def get(self, src, dst):
        subprocess.run(["scp", "-q", "-r", *self.base, f"root@{self.ip}:{src}", str(dst)], check=True)

    def ready(self, deadline):
        while time.monotonic() < deadline:
            r = self.ssh("cloud-init status --wait >/dev/null; echo ok", check=False, timeout=600)
            if r.returncode == 0 and "ok" in r.stdout:
                return
            time.sleep(5)
        raise TimeoutError(f"{self.role} {self.ip}: no ssh")


def durable_key():
    if not KEY.exists():
        KEY.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "strims-relayload", "-f", str(KEY)],
                       check=True)
    return KEY.with_suffix(".pub")


def create(a, role, plan, loc, name, user_data, out):
    """Creates one host; its node lands in out[role] (or its error)."""
    try:
        out[role] = cloudctl("-p", a.provider, "nodes", "create", "--name", name, "--location", loc, "--plan", plan,
                             "--image", IMAGE, "--ssh-key", str(durable_key()), "--user-data", str(user_data),
                             "--label", LABEL, "--wait")
    except subprocess.CalledProcessError as e:
        out[role] = RuntimeError(f"{role}: {e.stderr.strip()}")


def git_head():
    """This checkout's commit, and whether its tracked files differ from it."""
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, check=True, capture_output=True,
                          text=True).stdout.strip()
    dirty = subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=ROOT, check=True,
                           capture_output=True, text=True).stdout.strip()
    return head, bool(dirty)


def gen_command(a, profile, relay_ip, cell, env):
    head, dirty = git_head()
    ssh = "ssh -i /root/relay_key -o BatchMode=yes -o StrictHostKeyChecking=accept-new"
    host = f"root@{relay_ip}"
    args = [
        f"{REMOTE}/strims-relayload", "run",
        "--profile", profile, "--svc", f"{REMOTE}/strims-svc", "--out", "/root/runs",
        "--tls", f"{REMOTE}/tls",
        "--relay-exec", f"{ssh} -o ExitOnForwardFailure=yes -L {TUNNEL_PORT}:127.0.0.1:{API_PORT} {host}",
        "--relay-svc", f"{REMOTE}/strims-svc", "--relay-db", "/var/lib/relayload/strims.redb",
        "--relay-tls", f"{REMOTE}/tls",
        "--relay-api-listen", f"127.0.0.1:{API_PORT}", "--relay-api", f"ws://127.0.0.1:{TUNNEL_PORT}/api",
        "--relay-public", f"{relay_ip}:{RELAY_PORT}", "--relay-bind", f"0.0.0.0:{RELAY_PORT}",
        "--relay-sampler", f"{ssh} {host} {REMOTE}/strims-relayload sample --pid-of strims-svc",
        "--cell", cell, "--commit", head, "--dirty", str(dirty).lower(),
        "--deadline-s", str(a.run_minutes * 60 - FINISH_SECONDS),
    ]
    for flag, v in (("--max-viewers", a.max_viewers), ("--start", a.start), ("--step-s", a.step_s)):
        if v:
            args += [flag, str(v)]
    for k, v in env.items():
        args += ["--env", f"{k}={v}"]
    return f"ulimit -n $(ulimit -Hn); timeout {a.run_minutes * 60} " + shlex.join(args)


def run(a):
    a.profiles = len(a.profile)
    if not a.yes:
        quote(a)
        sys.exit("spends money: rerun with --yes")
    bins = [Path(a.bin_dir) / "strims-svc", Path(a.bin_dir) / "strims-relayload"]
    for b in bins:
        if not b.exists():
            sys.exit(f"{b}: build it first (cargo build --release -p strims-svc -p strims-relayload)")
    profiles = [p if not (HERE / "profiles" / p).exists() else f"{REMOTE}/profiles/{p}" for p in a.profile]
    pick = quote(a)
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    d = ROOT / "target" / "relayload" / stamp
    d.mkdir(parents=True)
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", f"relayload-{stamp}",
                    "-f", str(d / "relay_key")], check=True)
    minutes = SETUP_MINUTES + a.profiles * a.run_minutes + 60
    ud = (HERE / "user-data.yaml").read_text().replace("@GEN_KEY@", (d / "relay_key.pub").read_text().strip())
    (d / "user-data.yaml").write_text(ud.replace("@MINUTES@", str(minutes)))
    loc = pick["location"]
    durable_key()
    print(f"session {stamp} in {d}")
    nodes = {}
    try:
        # One at a time: a key Hetzner hasn't seen is added by the first
        # create, and two at once race to add it.
        for role in ("relay", "gen"):
            create(a, role, pick[role], loc, f"bench-relayload-{stamp}-{role}", d / "user-data.yaml", nodes)
            if isinstance(nodes[role], Exception):
                break
        (d / "nodes.json").write_text(json.dumps({k: v for k, v in nodes.items() if isinstance(v, dict)}, indent=1))
        if errs := [v for v in nodes.values() if isinstance(v, Exception)]:
            raise errs[0]
        relay, gen = (Host(r, nodes[r], d / "known_hosts") for r in ("relay", "gen"))
        deadline = time.monotonic() + 900
        relay.ready(deadline)
        gen.ready(deadline)
        print(f"relay {relay.ip}, generator {gen.ip}: up")
        subprocess.run([str(bins[1]), "cert", "--out", str(d / "tls"), "--ip", relay.ip], check=True)
        for h in (relay, gen):
            h.put([*bins, d / "tls"], f"{REMOTE}/")
        gen.put([HERE / "profiles"], f"{REMOTE}/")
        gen.put([d / "relay_key"], "/root/relay_key")
        gen.ssh("chmod 600 /root/relay_key")
        plan = pick["relay"]
        cell = f"{a.provider}/{plan}@{loc}"
        env = {"vendor": a.provider, "plan": plan, "location": loc, "gen_plan": pick["gen"],
               "gen_cpus": pick["plans"][pick["gen"]]["CPUs"], "session": stamp}
        for i, p in enumerate(profiles):
            print(f"[{i + 1}/{len(profiles)}] {p}")
            relay.ssh("pkill -x strims-svc; sleep 1; rm -rf /var/lib/relayload/*", check=False)
            log = d / f"profile-{i}.log"
            try:
                r = gen.ssh(gen_command(a, p, relay.ip, cell, env), log=log, check=False,
                            timeout=a.run_minutes * 60 + 120)
                print(f"  exit {r.returncode}; log {log}")
            except subprocess.TimeoutExpired:
                print(f"  timed out; log {log}")
        relay.ssh("pkill -x strims-svc", check=False)
        gen.get("/root/runs", d)
        print(f"runs in {d / 'runs'}")
        if a.ingest:
            subprocess.run([sys.executable, str(ROOT / "hack" / "sim-db" / "simdb.py"), "relayload",
                            str(d / "runs"), "--name", stamp], check=True)
    finally:
        if a.keep:
            print(f"kept: {', '.join(n['Name'] for n in nodes.values() if isinstance(n, dict))}")
        else:
            known = [n for n in nodes.values() if isinstance(n, dict)]
            delete(a, known)
            try:
                gone = {n["ID"] for n in known}
                delete(a, [n for n in labelled(a)
                           if n["Name"].startswith(f"bench-relayload-{stamp}-") and n["ID"] not in gone])
            except subprocess.CalledProcessError as e:
                print(f"LISTING FAILED ({e.stderr.strip()}): run cloud.py cleanup --yes", file=sys.stderr)


def delete(a, nodes):
    for n in nodes:
        try:
            cloudctl("-p", a.provider, "nodes", "delete", n["ID"])
            print(f"deleted {n['Name']}")
        except subprocess.CalledProcessError as e:
            print(f"DELETE FAILED for {n['Name']} ({n['ID']}): {e.stderr.strip()}; run cloud.py cleanup --yes",
                  file=sys.stderr)


def labelled(a):
    """The provider's nodes labelled strims.gg/bench=relayload."""
    listed = (cloudctl("-p", a.provider, "nodes", "list") or {}).get(a.provider) or []
    return [n for n in listed if (n.get("Labels") or {}).get("strims.gg/bench") == "relayload"]


def cleanup(a):
    mine = labelled(a)
    for n in mine:
        print(f"{n['ID']} {n['Name']} {n['State']}")
        if a.yes:
            cloudctl("-p", a.provider, "nodes", "delete", n["ID"])
            print("  deleted")
    if mine and not a.yes:
        print("rerun with --yes to delete them")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("quote", "run", "cleanup"):
        p = sub.add_parser(name)
        p.add_argument("-p", "--provider", default="hetzner")
        p.add_argument("--yes", action="store_true")
        if name == "cleanup":
            continue
        p.add_argument("--plan", default="cx33,cpx32", help="relay plans, the first orderable taken")
        p.add_argument("--gen-plan", default="ccx33")
        p.add_argument("--location")
        p.add_argument("--run-minutes", type=int, default=14)
        p.add_argument("--profiles", type=int, default=2)
        if name == "run":
            p.add_argument("--profile", action="append", required=True)
            p.add_argument("--bin-dir", default=str(ROOT / "target" / "release"))
            p.add_argument("--max-viewers", type=int)
            p.add_argument("--start", type=int, help="weighted viewers in the first step")
            p.add_argument("--step-s", type=int, help="a step's length")
            p.add_argument("--keep", action="store_true")
            p.add_argument("--ingest", action="store_true")
    a = ap.parse_args()
    {"quote": quote, "run": run, "cleanup": cleanup}[a.cmd](a)


if __name__ == "__main__":
    main()
