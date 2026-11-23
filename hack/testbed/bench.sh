#!/usr/bin/env bash
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# The TCP bench (strims-sim's bench module) on the calibration testbed:
# run.sh's shaped containers, each running testbed_bench in place of a
# node, writing on the schedule given, and then the same bench under the
# sim's WAN model, so the two can be compared (bench.py).
#
#   hack/testbed/bench.sh <out dir> <schedule file>
#
# run.sh's settings apply (VIEWERS, SEED_UP_MBIT, QUEUE_MS, SEED_UP_STEPS,
# TOPOLOGY, ...; SECS is the schedule's length), from the environment or
# the schedule's `# env:` lines (hack/testbed/bench/ holds the cases). Writes run.sh's files to
# <out dir> (node-<i>.jsonl is each node's bench log), the schedule as
# <out dir>/schedule (run.sh's SCHEDULE), and the sim's logs to <out dir>/sim (send buffers)
# and <out dir>/sim-tcp (and their window model). BENCH_BIN is the
# testbed_bench binary (default target/release/examples/testbed_bench),
# built by `cargo build --release -p strims-sim --example testbed_bench`.
# BENCH_WEBRTC=1 runs the links over WebRTC data channels (testbed_bench's
# --webrtc): str0m on the testbed, and in the sim the window model's data
# channels (<out dir>/sim-tcp) and str0m's stack on the sim's sockets
# (<out dir>/sim-str0m). Browser nodes (run.sh's KINDS) run the bench page
# (hack/testbed/bench/page) over their own data channels, so they need
# BENCH_WEBRTC=1; the sim runs them as native nodes. Such a run checks
# that BENCH_BIN and the page carry one sources hash (run.sh's stamp check,
# hack/testbed/stamp.py), so BENCH_BIN needs its stamp (`stamp.py write`
# after the build), and bench.sh stamps the page, which is this checkout's
# own source, before each such run (hack/testbed/bench/page.stamp,
# ignored by git).

set -euo pipefail

out=${1:?usage: bench.sh <out dir> <schedule file>}
schedule=${2:?usage: bench.sh <out dir> <schedule file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${BENCH_BIN:-$root/target/release/examples/testbed_bench}
[ -x "$bin" ] || { echo "no testbed_bench at $bin" >&2; exit 1; }
# A schedule's `# env: KEY=value ...` lines set run.sh's settings (a value
# with spaces in quotes).
while read -r kv; do
  [ -n "$kv" ] && export "${kv?}"
done < <(sed -n 's/^# env: //p' "$schedule" | xargs -n1)
mkdir -p "$out"
page=$root/hack/testbed/bench/page
case " ${KINDS:-} " in
  *" firefox "* | *" chromium "*)
    python3 "$root/hack/testbed/stamp.py" write "$page" >/dev/null ;;
esac
args="--schedule /out/schedule${BENCH_WEBRTC:+ --webrtc}"
SCHEDULE=$(realpath "$schedule") NODE_BIN=$bin NODE_ARGS=$args BROWSER_BIN=$bin BROWSER_ARGS=$args RELAY=0 \
  WEB_BUNDLE=$page SECS=${SECS:-30} \
  "$root/hack/testbed/run.sh" "$out"
# Competing uploads and data channels need the window model.
if [ -z "${COMPETE:-}" ] && [ -z "${BENCH_WEBRTC:-}" ]; then
  "$bin" --sim "$out" --out "$out/sim"
fi
"$bin" --sim "$out" --out "$out/sim-tcp" --window
if [ -n "${BENCH_WEBRTC:-}" ]; then
  "$bin" --sim "$out" --out "$out/sim-str0m" --window --str0m
fi
