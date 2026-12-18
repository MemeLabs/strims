# The twin and the TCP bench

**The twin.** `simdb.py twin 'testbed/NAME' --name NAME-twin --bin
SCENARIOS --seeds 8` runs strims-sim's `calibration_star` with each
cell's knobs (a scenarios test binary from `cargo test --release -p
strims-sim --test scenarios --no-run`), its runs a side's from the
catalog (index first; `farm/RUN/%` for a farm run's, `--kind` and
`--side-arm` as testbed_side's). It steps strims-sim's default 250 µs
(`Scenario::tick`), so a hop keeps its sub-ms delay and a link
setup's messages that cross within a ms keep the testbed's order,
which a whole-ms step rounds away. A native node's setup work that
waits on the host's vCPUs still resumes on tokio's whole ms
(setup_cost's `HostCpus`), so it can go on up to a ms late. A twin of
one run (a side of one, as a joins-paired twin's is) sets its clocks'
epoch phase to the run's (`STRIMS_SIM_CAL_EPOCH_MS`, the ms of its second the stream started
at, which the fold records), so its upload meter's 100 ms grid sits
against the stream's writes as the run's did; a twin of runs that
started at different ms of their second leaves it out, each of its
seeds drawing its own. A run's Chromium nodes' cost of a packet on
their network thread, set by the host's CPU model (EPYC 9R45 5.4 µs,
9R14 12.3, 7R13 18.1, the dev VM 15.4), is its twin's
(`STRIMS_SIM_CAL_PACKET_COST_US`, which the fold reads from the long
trains of a Chromium node's offered capture, else, and always in a
TRACE_SCTP run, from the CPU model run.sh writes to the out dir's
`cpu`, else a farm run's row's `cpu_model`: strims-sim's
`testbed::thread_cost`); the bench sim takes its
run's too. The fold records that model beside it
(`STRIMS_SIM_CAL_CPU`), which the twin takes as its runs' one model,
else each seed its paired run's (`testbed.twin_cpu`): its Chromium
seed's frame writer runs as late as that CPU's, its whole-second writes
apart (strims-sim's `late::WRITER_BY_CPU`), unless
`STRIMS_SIM_WRITER_CPU=off`, and a native seed's or viewer's (not a
browsers cell's relay's) link dials and link-setup
messages each take its thread that CPU's time on the testbed host's
vCPUs, which all its native nodes share (4 up to 16 nodes, else 8, as
`testbed.HOST_CORES`) in the kernel's 3 ms slices (2.25 ms on 4), 1 ms
either side, round robin, the threads that become runnable together in
an order of the run's draw, before it handles the message, its pass's
writes after its last
(strims-sim's `setup_cost`:
`SETUP_BY_CPU`, EPYC 9R14's alone, and `HostCpus`), unless
`STRIMS_SIM_SETUP_CPU=off`. The fold records the model for every run,
native or browser, whose `cpu` or farm row names it; a fold made before
it read the farm row, or before it recorded native runs' model, records
none for them: refold, or give the twin its runs'
(`--env STRIMS_SIM_CAL_CPU=...`). A cell's twin takes its runs'
median where they all ran on one CPU model, else each twin seed its
paired run's (`testbed.twin_cost`), so a farm cell whose repeats ran on
two instance types is twinned on both; a cell with a run of no recorded
model (its run dir from before `cpu`, of no farm row's) pairs too, as
one model's runs' costs spread wider than two models' lie apart. So are its browser
pages' offer times, their host's too: a Firefox page's gathering end
after its node's connect and its offer's post after that, and a
Chromium page's first setting (`STRIMS_SIM_CAL_FIREFOX_GATHER_MS`,
`STRIMS_SIM_CAL_FIREFOX_POST_MS`, `STRIMS_SIM_CAL_CHROMIUM_SET_MS`,
a comma list, a node of its kind each in node order, from
node-<i>.err's `rtcTiming` and the offered captures, else one value by
CPU model: strims-sim's `testbed::offer_timing`); each twin page takes
its node's, by its rank among its kind's, and a cell of one model's
runs each node's median (`testbed.twin_offer`). A run's seed steps
where steps.log stamps them, less the seed's egress delay, as its own
scenario does (`STRIMS_SIM_CAL_SEED_UP_STEPS_MS`, ms of stream: tens of
ms past their schedule), and its twin with them: a cell's takes their
median where its runs' times of each step lie within 2 ms
(`testbed.twin_steps`), else each twin seed its paired run's. A log
from before run.sh stamped when the tc applied (two columns) gives the
exec's return, upper bounds (`STRIMS_SIM_CAL_SEED_UP_STAMP=exec`, no
twin knob). A cell's
twin logs the seed's packets
where its runs hold them in the catalog (a PCAP=1 run's every node:
`STRIMS_SIM_PACKET_LOG`, which `testbed.cells_in` adds), which the wire
fits read at their `at_node`; `--packet-hosts all` (or host numbers)
logs more of the hosts the runs hold, a log held to the run's end; a
host no cell's runs hold is refused before any twin runs. A
fit none of whose model runs holds a row of a table a reading takes (a
twin without that log) fails the query, naming the table and its knob,
rather than fail the reading. A table the catalog lacks, which none of
its runs logs (a tier's lake, its runs PCAP=1 without TRACE_SCTP or
LINK_LOG), leaves its readings unscored and the rest scoring: each of
them a row, pass NULL, whose `caveat` names the table and the settings
that keep it, or an index older than the lab's registration of it
(`bench_logs`). sctp_fit_of's unruled readings have pass NULL too,
their caveat NULL: tell the two apart by caveat.
sctp_fit_of's model side is the twin of the testbed's logged cell
(TRACE_SCTP), whose wire is the log-off cell's twin's (the sim's SCTP
log moves nothing).
The macros `twin_runs_of` and
`twin_fit_of` compare the two over the same tables (`simdb.py describe
twin_fit_of`): a side is `testbed_side(SRC_LIKE, kind := ..., arm :=
...)`, and twin_fit_of gives each cell's medians and the testbed runs'
place among the twin's seeds (b_quantile). Both score each run's stream
by default, from 10 s to its own SECS (`twin_window_of`): a twin records
10 s past its stream and a testbed run about 5, where the meter reads
nothing and the lag is carried. `effects` scores one against
the other, a testbed run paired with the twin seed of its number.
`simdb.py criterion TB_LIKE TW_LIKE --kind K` scores crates/PLAN.md's
meter-search resume criterion (the macro `twin_criterion_of`): each
group's and measure's readings, bars and verdict, and each cell's runs a
side; `--paired` takes each testbed run against its own joins-paired
twins (arm `pair-r<n>`, of its seed n) where its cell has them;
otherwise the cell's twins. seed_budget is judged within each of its
states (floor and upper), never by a ratio of cell means: a run settles
in one, so a cell's mean over 8 runs swings with how many did. How
many runs sit at the floor is floor_p's, an exact test stratified by
cell (`fisher_strata_p`): floor shares differ between cells, so counts
pooled over a group with more repeats in some cells than others (32
testbed runs an at-once cell, 8 an arrivals one, against 32 twin seeds
each) differ where no cell's shares do. It tests the testbed's total
over a group's cells, so cells shifted in opposite directions offset:
the arrivals and at-once groups gate apart, but a shift that cancels
within one goes unseen. A verdict
of underpowered is a gating state's interval across a bound, or a gating
state no cell holds on both sides: it is settled by more testbed runs,
not by a model change tuned to its point ratio. The places table (non-gating) shows where
the testbed runs stand among their twins. The bare TCP bench is
`hack/testbed/bench.sh` with `benchsuite.py run` and `benchsuite.py
score`, over the cases in hack/testbed/bench/. Its sim (`benchsuite.py
sim`, testbed_bench `--sim`) gives each uplink the run's tbf bucket, as
the tier's twins' `tbf` class does; `--no-bucket` drains it at its rate
alone. Its comparison
(`hack/testbed/bench.py`) reads a run's uplink queue and qdisc tree
through a release testbed_tables (`--uplink`; `TABLES_BIN`, else `cargo
build --release -p strims-sim --example testbed_tables`). A case with
browser KINDS passes run.sh's stamp check only with testbed_bench
stamped (`hack/testbed/stamp.py write
target/release/examples/testbed_bench` after the build); bench.sh
stamps the bench page itself before such a run, its stamp untracked
beside it (hack/testbed/bench/page.stamp, gitignored).
