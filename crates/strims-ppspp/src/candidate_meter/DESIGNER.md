# For whoever writes a candidate meter

This file, with the candidate meter's docs, is all there is to go by. Paths
are the repository's, in your own worktree. What is under "Read" is open to
you. **Anything not under "Read" is closed**, whether or not it is named below:
don't open, search or print it.

## Read

- `crates/strims-ppspp/src/candidate_meter/`: this file, the trait, every
  input and the types it carries (`mod.rs`), the input types (`input.rs`),
  where a candidate is named (`registry.rs`).
- `crates/strims-base/src/time.rs` (`strims_base::time`).
- The corpus's inputs, in the `study/` directories your task names (two), a
  file a node and incarnation: `<study>/<run>/<node>.ppcap.zst`. A file is
  that node's meter inputs over one run; a crashed node's ends early. Times
  are the file's own: nothing relates those of two files. The ids say
  nothing. Nodes of one run share its directory. Read the files by
  `strims_sim::meter_capture::study` alone:

      pub fn study(
          path: &Path,
          f: impl FnMut(Time, Delivered) -> Result<(), String>,
      ) -> Result<bool, String>

  It hands `f` each input with its time, in order, as a candidate is handed
  them (`Delivered::get` is the `MeterInput`), and returns `true` where the
  file ends inside a record.
- What you write yourself.

## The target

A reading is judged against the capacity of the node's uplink: what the link
could carry for the node over the second then, in the bytes a runner writes and
within the node's own rate limit, **whatever else shares the link**. Another
app's upload on it takes nothing off the target: a meter that reads what such
an upload leaves the node reads low.

## The gate

The baseline is a meter called `main`. A candidate passes where it beats `main`
in all 12 groups: the roles `seed`, `multi-swarm-seed`, `relay`,
`multi-swarm-relay`, `seed-and-relay` and `leaf`, each `filled` and
`unfilled`.

**Rows.** The truth is sampled over each node's run, and each sample is a row,
paired with the meter's last reading at or before it. No reading (`None`, none
yet, or not finite) counts as 1 byte per second, as does any under 1. A row is
scored

- from the warm-up's end, 10 s after the later of the node's first record and
  the first swarm's start, to the stream's end, within the node's life;
- where the truth is above 0;
- where what the node wrote over that second is known (it decides the fill);
- not in the 3 s after a step of the node's own uplink capacity.

**Role**, from the node's inputs over the second up to the row: the most hybrid
swarms with channels of any tick, whether it seeded one, and whether it had a
child in a swarm it didn't seed.

| seeds | has a child in one it doesn't seed | swarms | role |
|---|---|---|---|
| yes | yes | any | `seed-and-relay` |
| yes | no | one | `seed` |
| yes | no | more | `multi-swarm-seed` |
| no | yes | one | `relay` |
| no | yes | more | `multi-swarm-relay` |
| no | no | one | `leaf` |
| no | no | more | `multi-swarm-leaf`, reported, not gated |

A row without a swarm is left out.

**Fill.** A row is `filled` where the node was writing 0.7 of the truth or more
over that second, `unfilled` otherwise. Only the scorer knows which.

**Scores.** The error is `log2(reading / truth)`. A node counts in a group
where it has 10 rows or more there, with the median of its rows' |error|. A
run's figure is the median over its nodes, a group's the median over its runs.
A group passes where the candidate's figure is below `main`'s **and** the 95 %
bootstrap interval of the median over runs of (candidate less `main`) lies
wholly below 0; runs of one condition are resampled together. A group of fewer
than 32 runs fails.

Reported besides, and not gated: rows while another app's upload shares the
node's uplink (`competing`; they count in the 12 groups too), and every node
replayed blind (`blind`: no `Unsent` inputs and `reads_unsent` false).

## Rules of the design

- **One meter for every node.** No switching on a role: the node's role, or
  what makes it up, picks no part of the computation or of the answer.
- **Constants are derived** by reasoning from what the inputs and the protocol
  are, and the derivation written beside each. None is searched or fitted, by
  sweeps over the inputs or by trying values across DEV uses.
- **Neighbours lie.** What one peer claims, or how it behaves, must not move
  the reading far or unboundedly.
- **No allocation after construction**; memory and work a call are bounded
  whatever a neighbour sends, and whatever number of peers and swarms come.
- **Deterministic**, and it builds for `wasm32` (`mod.rs`, "Rules a candidate
  keeps").
- **Causal.** A reading depends on the inputs before it alone.

## Types

A candidate is a module of `strims-ppspp`, so its paths begin `crate::`.
`mod.rs` ("Types from outside this directory") and `input.rs` give the fields.

- `crate::candidate_meter::CandidateMeter`.
- `crate::candidate_meter::input`: `Delivered`, `MeterInput`, `MeterTick`,
  `SwarmFacts`, `ChannelFacts`, `Class`, `MeterLinkKind`.
- `crate::{PeerKey, SwarmKey, FrameRead, PushReadReport, ReadUnit,
  SeedAllocation}` and `crate::codec::Stream` (`u16`).
- `strims_base::time::{Time, Duration, Stamp}`, `strims_base::path::PathReading`,
  `strims_base::math`.
- `strims_binmap::Bin`, for `ReadUnit::bin`.

A unit test builds its inputs from these, every field public:

- An input as `Delivered::new(input).unwrap()` (`None` of `MeterInput::Meter`
  alone). `SwarmFacts::budget` is `None`.
- Distinct keys from a map of its own: `let mut peers =
  slotmap::SlotMap::<PeerKey, ()>::with_key(); let a = peers.insert(());`, and
  the same with `SwarmKey`.
- A unit as `ReadUnit { bin: strims_binmap::Bin::new(layer, offset), bytes,
  span }`. `Bin::new` is `const fn(layer: u64, offset: u64) -> Bin`, the bin at
  `offset` in `layer` (up to 63), and `unit()` is that `offset`, saturated at
  `u32::MAX`: the number `MeterInput::Taken`'s `unit` has of the same unit. 0
  serves as a test's `layer`.
- A `PushReadReport`'s `units` as `[Some(older), Some(newer)]`, or
  `[Some(unit), None]`.
- `Time::from_unix_nanos`, `Duration::from_millis`, `Stamp::from_nanos`.

## Write, build, try

A meter is a module of its own in `candidate_meter/`, declared in its
`mod.rs`, with its line in `registry.rs`:

    ("NAME", || Box::new(super::module::Meter::new())),

`NAME` is 1 to 32 of letters, digits, `_`, `.` and `-`, the first a letter or
digit, and neither of the two `registry.rs` says are taken. It may use `std`
(within the rules above), `strims_base`, `strims_binmap` and `slotmap`. Change
no `Cargo.toml` or `Cargo.lock`, and no file but your own modules, those two
lines' files and programs of your own: a candidate's bench must replay `main`
unchanged.

Run these, from your worktree's root, and no other `cargo` command: others
print closed things. Put `nice` before each.

    # its unit tests alone (inline, or in its own directory)
    cargo test -p strims-ppspp --lib candidate_meter::module::
    cargo clippy -p strims-ppspp --lib
    cargo build -p strims-wasm --target wasm32-unknown-unknown
    rustfmt --edition 2024 crates/strims-ppspp/src/candidate_meter/mod.rs
    # replay one node: a line a tick, the reading or `null`
    cargo build --release -p strims-sim --example meter_bench
    target/release/examples/meter_bench inputs NAME <study>/<run>/<node>.ppcap.zst
    target/release/examples/meter_bench inputs --blind NAME <study>/<run>/<node>.ppcap.zst

Always give `meter_bench` the word `inputs` and your own candidate's `NAME`:
no other name, flag or subcommand. Study the inputs with programs of your own,
examples in `crates/strims-sim/examples/` under new names (open none of those
there), run by

    cargo run --release -p strims-sim --example YOURS -- ARGS

Running what is built is not reading `target/`. If a compiler's message points
into a closed file, don't open it.

## A DEV use

The scores come from the scorer alone, which only the coordinator runs. There
are **20 DEV uses** in all, and a use is spent once charged, whatever it ends
with.

**To ask for one**, commit in your own worktree, which is expected of you:

    git add <your files>
    git commit -qm "<a line>"
    git rev-parse HEAD

(no other git command, and never push), and hand the coordinator the
candidate's `NAME`, that full commit id, and a line saying what changed. The
coordinator can also make a dry use, which checks and replays and neither
scores nor charges.

**Checked before a use is charged** (a failure spends nothing):

- the commit builds `meter_bench`, offline and with its `Cargo.lock` as it is;
- on a few DEV nodes, that bench reads `main` as the pinned one does, and the
  candidate gives a reading a tick, the same bytes when replayed again, plain
  and blind, and of inputs cut short before a tick exactly what it read of
  those ticks in the whole.

**The sandbox.** The build has the commit's tree, the toolchain and the
downloaded crates, and no network or repository. A replay is one process for
one node of one run: the bench and that node's inputs on its input, no
environment, files or network, 1 GiB of address space. The check's replays
have 120 s a round, and a use's replays together half an hour and 0.1 s each.
A candidate that fails or runs out in the use itself spends it.

**What comes back** is one file the coordinator hands you, the use's designer
view. It is all you get of a use: ask for no other output, message or file of
the scorer's. A use refused before it is charged leaves none (your commit
failed one of the checks above), and a spent use that failed says only that.
It holds, for the whole of DEV: of each gated group, of
`multi-swarm-leaf`, of all rows pooled and of the `competing` and `blind`
groups with 32 runs or more, the runs and rows, the candidate's |error|, the
size of its median error (`|e50|`), the 10th, 50th and 90th percentiles of its
signed error, its shares within 25 % of the truth, under 0.6 of it and over
1.5 of it, and the paired candidate less `main` |error| with its interval; each
gated group's pass or fail and the whole's; at how many ticks it read nothing;
and the ids of up to 10 DEV runs where it did worst against `main`.

## Closed, among all else

- `~/.claude/` and every `.claude/` (your own worktree and the `study/`
  directories may lie under one): memories, logs, skills, job and scratch
  files.
- All of `target/`, in this checkout and every other, but the `study/`
  directories above.
- Every other file under `crates/`, `Cargo.toml`s among them; all of `hack/`
  and `docs/`; every other directory.
- Search and navigation across the tree (`grep`, `find`, language servers,
  `cargo doc`), but within what is under "Read".
- Git's history (`log`, `show`, `blame`, diffs of commits), other branches and
  worktrees, and the shared git directory.
