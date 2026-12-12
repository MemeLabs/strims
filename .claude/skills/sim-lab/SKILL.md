---
name: sim-lab
description: The strims sims' results and the lab CLI that queries them. Use for any question about the sims' results (experiments, farm or suite runs, arms, cells, seeds, collapses, lag, stalls, playback, overhead, scorecards, "did X help", comparing commits or branches), and for planning or running sim experiments. Use it before querying sim data or writing any analysis code over it.
---

# The sim lab

Every sim result this machine knows of, local suite runs and farm runs of
strims-sim, is in one read-only DuckDB catalog (a DuckLake), with suite.py's
scoring as SQL macros. The CLI below answers questions over it. Run each
tool as `python3 SCRIPT` from any checkout or worktree: the scripts re-exec
under hack/'s uv venv, and every worktree reads the main checkout's
target/sim-db.

When the user mentions their selection, chart or console tab, or you're pointing them at a
result: sim-console (`ui.py`).

Changing what the sims record or the lab computes (a row field, a metric
or dimension, a sim table, an event kind, a report command, a saved view):
sim-metrics.

## Start here

    python3 hack/sim-db/simdb.py describe            # the topics, and every table, macro, saved view and event kind
    python3 hack/sim-db/simdb.py describe glossary   # the terms: cells, arms, the verdict, collapses, phases, ...
    python3 hack/sim-db/simdb.py describe events     # the event kinds (crates/strims-wan/vocab.toml) and their counts
    python3 hack/sim-db/simdb.py describe metrics    # the scored metrics and the lab's macro metrics (crates/strims-wan/metrics.toml)
    python3 hack/sim-db/simdb.py describe dimensions # what results are cut by: each dimension's definition and values
    python3 hack/sim-db/simdb.py describe NAME       # a table's columns and notes, a macro, a view's params and SQL, a kind

Every name has one definition. A recorded name (a row field, a series_meta
key, a table's column) is declared in crates/strims-wan/fields.toml, and a
metric or dimension in crates/strims-wan/metrics.toml. `describe` reads
both, so take a name's meaning from it, not from a guess at the name.

## Reading the names

- **Populations.** A quantity recorded for honest and dishonest peers is
  written as its `_honest` and `_dishonest` parts. An unsuffixed value
  beside them covers every peer, and exists only where the parts can't
  rebuild it (a quantile, a distinct count). Goals and guardrails read
  `_honest`. Viewer-experience measures (lag, stalls, joins) count honest
  viewers only.
- **Renamed fields.** The `rows` view reads an older run's renamed field
  under its current name, sim by sim. `raw.rows` keeps what each run
  wrote. A name retired without a replacement exists only in older rows,
  and `describe NAME` says so.
- **Quantiles.** In your SQL take them with `sketch_quantile(x, p)`, or
  `sketch_quantiles(x, [50, 99])`, with p an integer percent. That is the
  lab's one method: a 128-bucket-per-doubling log sketch read at the
  bucket's lower bound, with an integer nearest rank. The sims' quantile
  fields, verdict.py and the reports all use it, so your numbers match
  theirs. Don't use DuckDB's quantile_cont or median, and don't put a bare
  `quantile_disc` in the same query as `sketch_quantile`: DuckDB merges
  them into one aggregate. The one exception is a testbed cell's medians
  of its runs against its twin's, in twin_fit_rows and twin_criterion_rows:
  two testbed repeats have no middle run, and a sketch's p50 would take the
  lower one, so they take quantile_cont's exact mean of the two (each run's
  place among the twin's seeds, b_quantile, is the comparison that needs no
  median at all).

## Which command

| Question | Command |
|---|---|
| Anything across experiments, and the scoring macros (effects, collapse_test, arm_score, structural, dynamics, fisher_p) | `simdb.py lake 'SQL' [--param name=value ...] [--json]` |
| What the console's pages show (scorecard, collapse_grid, playback, run_timeline, ...) | `simdb.py view` lists them; `simdb.py view NAME --param exp=... --param arm=...` runs one |
| Raw tables of a selection of runs, pulling their reads from S3 on demand | `simdb.py sql 'SQL' --src/--cell/--arm/--seed ... [--reads]` |
| Deep dives into a few runs | `simdb.py pooled`, `aligned EVENT`, `events`, `osc`, `spec`, `forecast`, `rows` (each takes a selection) |
| A study over the catalog's logs: the arrival forecast (is time the right predictor of when a neighbour holds a chunk?), seed coverage (how soon each chunk reaches a node but the seed and the dishonest viewers, by which route; the seed's children of each stream, dishonest viewers left out; the seed's invariants I1-I3; why late chunks were late, each one's cause from the seed log) | `simdb.py forecast-report`, `simdb.py coverage-report` (its definitions are the macros `coverage_runs_of`, `seed_children_of`, `coverage_chunks_of`, `seed_cover_of`, `seed_writes_of`, `seed_declines_of` and `coverage_causes_of`: `simdb.py describe macros`); `simdb.py --help` gives each `*-report` command's sections and what it reads |
| Whether each swarm-controller decision was right by the run's truth (admits, declines, sheds, the seed's copies, parent choices, refused grafts, prunes; STRIMS_SIM_DECISIONS=1 runs): error rates and costs by kind, role and fill, which kinds' cost an arm's change raised most, and how much of each false decline the meter's reading and the margin's target caused | `simdb.py decisions-report` (hack/simlab/decisions.py's docs define each judge and its thresholds) |
| Comparing arms | `python3 hack/sim-suite/suite.py score RUN:ARM RUN:ARM` (farm runs, the base first: a base the farm holds isn't run again); `suite.py race --flags A,B,...` races a knob's flags in local runs |
| Data the catalog lacks that S3 still holds (`farm.S3_KEPT_DAYS` days) | `simdb.py fetch --exp EXP [--tables reads]`, which prints what S3 charged |
| A farm run's flushes into the cache (a testbed run's tables, before `twin`) | `simdb.py pull --run RUN --commit SHA` takes one run of the name (below); `simdb.py prune --run RUN --commit SHA` removes another run's flushes from the cache, then `simdb.py index` |
| After new local runs | `simdb.py index` |
| fleetsim's runs (the relay-fleet controllers: `go run ./infra/cmd/fleetsim run`, which writes an invocation under its `--out`) | `simdb.py fleet DIR` folds an invocation as experiment `fleet/<stamp>` (cell the scenario, arm the controller and its settings), then `simdb.py index`; the macros `fleet_runs_of`, `fleet_relay_lives_of`, `fleet_churn_of`, `fleet_rebuys_of` and `fleet_bad_of`, and the views fleet_run and fleet_compare |
| Local runs | `suite.py run [--base REF] [--tier T] [--seeds N]`; `--tree-env KEY=VALUE` sets a knob for the working tree alone, `--env KEY=VALUE` for every arm, as part of each cell; `suite.py calibrate`, the base against itself at other seeds, gives the seed noise a tie band must clear |
| New farm runs (procedure: the sim-farm skill) | `suite.py farm ... --no-run` writes the matrices (target/sim-suite/farm/RUN-NN.toml); the main checkout's `python3 hack/sim-farm/farm.py estimate MATRICES...` quotes them; nothing runs without the user's explicit approval |
| What nodes decided and why, from a capture (strims-sim's `STRIMS_SIM_CAPTURE=<dir>`, a testbed run's `CAPTURE=1`) | `python3 hack/capture/analyze.py reduce DIR > run.jsonl`, then a table per question (the seed, queues, links, prunes, pulls, a node, holders, bytes, ...: its header) |

`simdb.py` is `hack/sim-db/simdb.py`. Each command's `--help` says more:
`simdb.py --help` holds the cache's selections and its tables' list
(`describe TABLE` gives a table's columns), and `simdb.py sql --help`
their joins.

- **One run of a name.** A rerun of the same matrices has the same run
  name, and S3 keeps every run's flushes under it for a week. After a
  bare `pull --run RUN`, both runs' jobs key into the same cells and
  seeds, so `testbed_side` and `simdb.py twin` fail with "runs share a
  cell, arm and seed". Pull one run with `pull --run RUN --commit SHA`
  (a sha or a prefix of 4 or more hex digits). An A/B's two commits need
  a `--commit` each. Add `--since TIME` when two runs share a commit,
  such as a setting changed in matrices git doesn't track. For a cache
  that already holds both runs, use `prune` with the same options, then
  `simdb.py index`. The cut is made per flush: a rerun that ran only
  some jobs leaves the others in the earlier run's flushes, next to the
  jobs it replaced. Rerun the whole set when you need one run's flushes
  alone.
- Put a query with `$name`s in single quotes: in double quotes the shell
  expands `$exp` to nothing.
- A `lake --param` value binds as JSON where it parses (`7`, `true`,
  `[1,2]`), else as text. Quote a string of digits as `'"007"'`. `view`
  params are text, as the console's pickers send them.
- Narrow the per-second and per-read tables to an experiment's jobs
  first: `JOIN experiment_jobs USING (k, src) WHERE exp_id = ...`.
  `describe tables` gives each table's grain.
- **Whose macros run.** `lake` (with or without `--param`) and `view`
  run the scoring.sql and METRICS of the checkout you run them from,
  over any lake (main's, or a private one under `SIM_DB_ROOT`), indexed
  since the edit or not (`catalog.scoring_served`). To compare a
  scoring change, run one query over one lake from the base's checkout
  and from the change's; no index between. Verdicts are an index's
  (a verdict.py change needs one). `describe` reads the catalog's docs,
  and the console and `ui.py rows` its macros (ui.py says when those
  aren't this checkout's).
- **From a branch's worktree,** an index leaves the verdicts and scoring
  macros that every session reads as main's. It derives the branch's own
  verdicts into that checkout's `target/sim-db-private`, which its `lake`
  and `view` read. Index a new table from main's checkout.
- **A lake of your own** is another cache root under `SIM_DB_ROOT`,
  which every command then reads and `index` writes. Never copy a
  root's lake/ (cp -r of target/sim-db): its catalog keeps the
  original's absolute data paths, so the copy's reads would be the
  original's files, and every reader and `index` refuse it, naming the
  route. Copy its cache/ and derived/ alone and index the copy, which
  makes its lake from them: `SIM_DB_ROOT=NEW python3 hack/sim-db/simdb.py
  index`. cp -al links their files (written whole and never changed in
  place) at no cost, on the same filesystem only: across one (into /tmp's
  tmpfs, say) it fails, and cp -a copies them. Without derived/ the
  copy's index derives every source's verdicts again, over a thousand
  for main's cache. A copy made whole mends the same way, its lake/
  removed first.
- **Tiers and knobs.** hack/sim-suite/suite.py's module docs describe
  the tiers; `suite.py list --tier T` prints a tier's cells, audience and
  settings. peers is the local directional tier (about half an hour of
  CPU at 4 seeds); scale is opt-in (50 to 1000 viewers, about 2.5 CPU
  hours, up to 6 GiB a run). Each checkout builds into its own
  target/sim-suite, the tree apart from the bases (`suite.TREE_CARGO`).
  The knobs are sweep.rs's `STRIMS_SIM_*` (its docs): `STRIMS_SIM_HOSTILE`,
  `STRIMS_SIM_CHURN`, pushpull's `STRIMS_SIM_PUSH_MODE` and
  `STRIMS_SIM_STREAMS`, seed-alloc's `STRIMS_SIM_SEED_PIN` and
  `STRIMS_SIM_SEED_LINKS`, `STRIMS_SIM_LOOPS` (not with
  `STRIMS_SIM_CAPTURE`), ...

## Which runs are evidence

- **strims-sim alone measures**, real nodes over turmoil. The ppspp sim
  (`crates/strims-ppspp/tests/sim.rs`) is a correctness harness: its
  links model no socket queue or acknowledgement and no node layer runs.
  Its timing is never evidence, and no lab tool runs it.
- **Defectors by default.** The measuring tiers (`suite.MIX_TIERS`:
  startup, peers, scale, robust) and the tiers built from their cells
  run the dishonest mix (`STRIMS_SIM_HOSTILE=mix`: 10–20 % of the viewers
  free riders and liars) where a cell names no hostile setting
  (`suite.with_mix`); smoke stays honest. An honest-only comparison is
  an explicit `STRIMS_SIM_HOSTILE=off` arm.
- **Older rows.** No row from before 44048b46 stands for a measuring
  cell: every one's env changed there. Hostile cells don't compare across
  7708ae2e, before which liars served data.
- **Honest viewers.** The verdicts, the viewer measures and the
  scenarios' checks (`complete_swarm`, `max_lag`, the progress invariant)
  read honest viewers alone. Before 357cd646 the checks owed defectors
  the stream, so a mix run's `passed` 0 there says nothing.

## Rules

- A farm run costs money. Quote it first with `farm.py estimate`, and run
  nothing on the farm without the user's explicit approval (procedure:
  the sim-farm skill).
- The data decides: when it clearly favours an option, record the
  decision in crates/PLAN.md and plan the default; when it is thin,
  propose the farm A/B that would settle it, not a pick.
- Reject a winner whose edge comes from what the sim lacks or holds
  fixed (a steady uplink, no competing flows): add that variation before
  ranking. An estimator must keep adapting mid-flight.
- The Docker testbed (hack/testbed) is one configuration: it checks that
  a mechanism exists on a real stack and that a fix does no harm there,
  never effect sizes or rankings, which the sims' breadth decides. A gap
  to its sim twin (`twin_fit_of`, the testbed skill) is the sim model's to fix.
- Report dynamics, not a bare p99. Lead with steady state and joins into
  a running swarm (most cells' viewers trickle in, `suite.TRICKLE`; the
  audience cells burst into a warm swarm): every viewer starting with
  the seed (the startup tier, the collapse reproducers) is a stress
  case, its tail a footnote. Keep startup tails apart from steady-state spikes
  (`dynamics(exp)`), and give stalls at the 1250 and 4250 ms playout
  delays. Put absolute values beside ratios.
- Judge lag against delivery's share of the 2 s target and 5 s maximum
  glass to glass: 1250 and 4250 ms (`verdict.DELIVERY_TARGET_MS`,
  `verdict.DELIVERY_MAX_MS`). A base median just under 1250 ms crosses
  on noise: read the interval.
- Read a testbed twin's `simdb.py criterion` verdict as it is: pass,
  fail or underpowered. Underpowered (a gating state's interval across a
  bound, or a gating state no cell holds on both sides) is neither, since
  its runs are too few to tell; more testbed runs settle it, not a model
  change tuned to its point ratio. Its floor_p is stratified by cell
  (`fisher_strata_p`); the floor counts beside it are pooled, so read a
  gap between their shares against floor_p, not as a fail. It tests the
  total over a group's cells, so shifts that cancel between them go unseen.
- Judge collapse counts by their Fisher p (`collapse_test`), never by
  which seeds collapsed. Leave structural cells (`structural(exp)`) out of
  totals, and say how many collapses they hold.
- Decide at 32 seeds; 8 rarely can. Before calling a cell a fail, check
  that the changed signal reaches a decision in the code. Confirm a
  winner on fresh seeds (3033 and up), not only on the seeds it was tuned
  on, and screen every seed of a cell, never only those that collapsed.
- The sims are deterministic: a binary, a cell and a seed always give the
  same run. A result is never "flaky", and a difference has a cause.
- Results are caches: no archive of rows, no importer of old ones.
  Compare against main; rerun what an older commit gave.
- If the CLI can't answer something, add a thin wrapper: the work goes in
  hack/simlab, and a command in simdb.py or catalog.py only parses and
  prints. Don't write an ad-hoc script over the cache's parquet files,
  and don't curl the console server. A new question over captures is a
  command of analyze.py (its fields the capture crate's), never a private
  script.
- A change to the lab's code passes the lab's goldens
  (`python3 hack/simlab/tests/golden.py check`). The whole check takes
  about 40 minutes, more than the 15 minutes a run may block, so run it
  as golden.py's six groups (`golden.GROUPS`, golden.py's docs), one at
  a time, each under `timeout 900`:

      python3 hack/simlab/tests/golden.py check --only cli,matrices,suite_test,simdb_test
      python3 hack/simlab/tests/golden.py check --only engine
      python3 hack/simlab/tests/golden.py check --only catalog1
      python3 hack/simlab/tests/golden.py check --only catalog2
      python3 hack/simlab/tests/golden.py check --only scorecards1
      python3 hack/simlab/tests/golden.py check --only scorecards2
