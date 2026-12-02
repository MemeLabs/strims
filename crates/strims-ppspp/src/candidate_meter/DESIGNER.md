# For whoever writes a candidate meter

Paths are the repository's. What is under "Read" is open to you. **Anything not
under "Read" is closed**, whether or not it is named below: don't open, search
or print it.

## Read

- `crates/strims-ppspp/src/candidate_meter/`: the trait and what every input
  means (`mod.rs`), the input types (`input.rs`), where a candidate is named
  (`registry.rs`).
- The types the inputs carry, these items and no more of their files:
  `PathReading` (`crates/strims-base/src/path.rs`); `PushReadReport` and
  `ReadUnit` (`crates/strims-ppspp/src/push_read.rs`); `FrameRead`, `PeerKey`
  and `SwarmKey` (`crates/strims-ppspp/src/runner.rs`); `Stream`
  (`crates/strims-ppspp/src/codec/messages.rs`); `SeedAllocation`
  (`crates/strims-ppspp/src/options.rs`).
- `crates/strims-base/src/time.rs` and `crates/strims-base/src/math/`
  (`strims_base::time`, `strims_base::math`).
- `crates/strims-ppspp/Cargo.toml`: what a candidate may depend on.
- The module docstrings, and no more, of `hack/meter-corpus/harness.py`,
  `scorer.py` (the rules) and `scores.py` (the scores).
- The corpus's inputs, in the `study/` directories your task names (a
  `target/meter-corpus/study/` and a `target/meter-corpus-supplement/study/`),
  which
  `strims_sim::meter_capture::read(path, f)` hands over, `f` a
  `FnMut(MeterRecord) -> Result<(), String>` taking each record (`at`, its
  time, and `input`, its `MeterInput`) in order. It returns
  `Result<bool, String>`, `true` where the file ends inside a record.
- What you write yourself.

## The target

A reading at a tick is judged against the capacity of the node's uplink: what
the link could carry for the node over the second then, in the bytes a runner
writes and within the node's own rate limit, **whatever else shares the
link**. Another app's upload on it takes nothing off the target: a meter that
reads what such an upload leaves the node reads low. Readings under one count
as all others do, and are also scored apart (`competing`).

## Build and try

A meter is a module in `candidate_meter/`, declared in its `mod.rs`, and its
line in `registry.rs`. Study the inputs with programs of your own, such as an
example in `crates/strims-sim/examples/`. To build the bench and replay a
node (running what is built is not reading `target/`):

    cargo build --release -p strims-sim --example meter_bench
    target/release/examples/meter_bench inputs [--blind] NAME <study>/<run>/<node>.ppcap.zst

Run nothing else of `meter_bench`, and never `inputs main`, `inputs uplink` or
`inputs --reference`: the old meters' readings are as closed as their code.

## Closed, among all else

- `~/.claude/`, all of it: memories, session logs, job and scratch files.
- All of `target/`, in this checkout and every other, but the `study/`
  directories above.
- `crates/strims-looped/`; in `crates/strims-ppspp/`, `src/lib.rs` (it
  describes the uplink meter), `src/upload_meter.rs`,
  `src/upload_meter_test.rs`, `src/uplink_meter/`, `src/looped_meter.rs`,
  `src/meter_obs.rs`, `src/meter_log.rs`, `src/queue_delay.rs`,
  `src/scheduler*`, `src/runner_test.rs`, the rest of `src/runner.rs`,
  `meter/` and `tests/`.
- In `crates/strims-sim/`: `src/measures.rs`, `src/bench/`,
  `src/meter_capture.rs`, the scenario code (`src/spec.rs`, the arrivals, skew
  and sweep) and `tests/`.
- The sim lake and its tools (`hack/simlab/`, the sim-lab and sim-metrics
  skills), wherever its data lie.
- `hack/looped-meter/`, `hack/meterbench/`, `hack/meter-corpus/corpus_spec.py`
  and `supplement_spec.py`, `crates/PLAN.md`, `crates/TRIED.md`.
- Git's history (`log`, `show`, `blame`, diffs of commits), other branches and
  worktrees, and the shared git directory, its `meter-corpus/` and
  `looped-meter/` above all; the corpus's and the supplement's `replay/`.
