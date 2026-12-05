#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Runs the sims' trial matrices, and the testbed's, on EC2 spot instances.

  hack/sim-farm/farm.py build  MATRIX...
  hack/sim-farm/farm.py run    MATRIX... [--max-vcpus N] [--families F,...]
                               [--regions R,...] [--max-region-vcpus N]
                               [--max-instance-cores N] [--work-per-boot K]
                               [--hours H] [--verify N] [--job-timeout MIN]
                               [--rotate-mb MB] [--keep] [--fresh]
                               [--local [--slots N] [--imds-url URL]]
  hack/sim-farm/farm.py estimate MATRIX... [--json] [run's options]
  hack/sim-farm/farm.py status [MATRIX] [--regions R,...]
  hack/sim-farm/farm.py stop   TARGET [--no-wait] [--regions R,...]
  hack/sim-farm/farm.py down   [MATRIX | --run RUN] [--regions R,...]
  hack/sim-farm/farm.py report MATRIX [--where KEY=VALUE ...] [--group KEY,...]
  hack/sim-farm/farm.py spend  [--csv DIR]

A matrix (matrices/*.toml) names tests that run one config from their
environment and print one `ROW {json}` line: a strims-sim sweep (target
"scenarios") under STRIMS_SIM_JOB=1, which runs the one seed
STRIMS_SIM_SEED names. It names the arms to run them at (git refs, each
with settings of its own or none), the environment its jobs share but for
those settings, and the axes whose product gives the jobs:

  package = "strims-sim"        # the tests' crate,
  target = "scenarios"          # integration test target
  test = "calibration_star"     # and test, or a list of tests (an axis)
  slot_mem_gib = 3              # the memory one job needs
  [arms]    name = "git ref"
            told = { ref = "git ref", env = { SIM_W = "on" } }  # an arm with settings
  [env]     SIM_X = "fixed"
  [axes]    SIM_Y = ["a", "b"]
  [canary]  STRIMS_SIM_STREAM_SECS = "5"  # overrides for the canary job (below)
  [report]  columns = ["field:mean,max", "num/den:ratio"]
            group = ["arm", "SIM_Y"]   # default: arm, test if there are
                                       # several, every axis but the seed
  [[derive]]                    # jobs that wait for another job's row:
  when = { SIM_Y = ["b"] }      # the jobs it selects
  from = { SIM_Y = "a" }        # wait for the job with this env instead,
  set = { SIM_Z = "field:round" }  # and take SIM_Z from its row

An arm is a git ref, or a table of `ref`, its git ref, and `env`, a table
read as [env] is: settings its jobs take (no other key; a table without
`env`, or with it empty, is its ref alone). A job's environment is [env],
its arm's settings over that, and its axes' values over both: a setting
may override [env], and one an axis sets is an error, as is a [[derive]]
`set` naming one. [[derive]]'s `when` may name a setting, selecting only
the jobs that have it; its `from` may name only variables every job it
selects has. A job of an arm with settings is the job a matrix with
those settings in [env] and the arm a plain ref gives, of the same id
and key (below), so either form reuses the other's rows. A testbed
matrix's arms are refs alone (below).

A [[derive]] table's jobs each wait for the job of the same arm, test
and environment but for `from`, which is a job of the matrix whether or
not the axes give it. They run once it has a row, with each variable of
`set` from a field of that row: as it is, or with `:round` to the nearest
integer, halves away from zero as Rust's f64::round does. A job matches
at most one table, and a job waited on waits on none. A derived job's id
hashes its environment and its table, not the values it takes: the job it
waits on fixes those.

An arm's source is the tree of what its binary is built from (Cargo.toml,
Cargo.lock, rust-toolchain.toml, crates/ and the vendored crates of
third_party/ at its commit), so commits elsewhere change nothing. build checks an arm's commit out in a worktree
under target/sim-farm/src, builds the test's release binary there with
CARGO_TARGET_DIR at target/sim-farm/cargo, which only farm builds use,
and CARGO_INCREMENTAL=0, and keeps it as
target/sim-farm/bin/<crate>-<target>-<source>. A build holds
target/sim-farm/build.lock from before its checkout until it keeps the
binary, so farm builds, of any checkout's farm.py, run one at a time (a
waiting one says so). Cargo names a workspace crate's artifacts the same
in every checkout and takes them as fresh while their sources are no
newer than their last build: under the lock a checkout is newer than
everything built in target/sim-farm/cargo before it, so every workspace
crate builds from it. The checkouts aren't under that target dir, where
cargo would record a crate's sources by their path there, in the last
build's checkout, and take the crate as fresh while that checkout is
there. Arms build from commits, never from the working tree.
target/sim-farm/bin-hashes.json keeps each
binary's sha256, hashed when it's built or first needed, and again only
if its size or mtime changes.

run builds what's missing, then keeps spot instances busy until every job
has a row. A test job's data is its tables (hack/sim-db), which the
instances keep and upload to S3 (below); what the run keeps here is an
index of them. A test matrix's state is target/sim-farm/<matrix>/:
index.jsonl (a line per finished job, with its arm, commit, binary's
sha256, key, environment, host and its zone, wall and CPU time, peak RSS,
the cache source and S3 location of its tables, `src` and `data`, and in
`row` the few fields of its row the controller reads: trace, frames,
bytes and reads_hash, and its matrix's [report] columns and [[derive]]
fields),
failures.jsonl, mismatches.jsonl and farm.log; a testbed matrix's keeps
rows.jsonl, its whole rows, instead. A test job's id hashes its
arm's source, the package, target and test, its environment and its
[[derive]] table, and names the job: in the matrix, to the workers, and in
what waits on it. Its key hashes the same with, for the source, the
binary's sha256 and how the worker runs it (worker.py's TEST_ARGS and
TEST_ENV), which covers what the source doesn't (the compiler, as
rust-toolchain.toml names a channel and not a release, the linker, build
scripts' C, the test's command line), and commits whose binaries are the
same bytes (a change to a crate the test doesn't link) share keys. A job
is done once an index line of its key younger than RETAIN_S (S3 keeps the
data a week) is in any matrix here (with --fresh, in one of the run's
own matrices: a run that may count only rows it made, as the controller
bench's held uses, takes no other run's), unless a mismatches.jsonl holds its
key (such a row isn't a function of the binary and the job), and a derived
job only once the job it waits on is done as well: a rerun skips the jobs
that have rows, a job whose binary or invocation changed runs again, as
does one whose data has expired (the sims are deterministic: it's
reproduced), and the lines of other matrices are copied in (below).
target/sim-farm/index-keys.jsonl indexes every test line by key (a line
of key, matrix, offset in its index.jsonl, job id and when it ran; the
newest line of a key is the one taken, and only if the line there is that
job's), and each run first takes in what the matrices' index.jsonl have
added since (index-keys-read.json keeps how far).

run takes several matrices at once: one queue holds their jobs, and one
set of instances runs them. A job two matrices share (the same source and
environment) runs once, and its line goes to each under that matrix's arm,
all but the first's with `from` naming the first. So do the jobs of one key
under several ids (arms, of one matrix or several, whose binaries are the
same bytes): the run's first job of the key runs for all of them, and each
gets a line of its own, of its id, arm and commit, all but the first's with
`from` naming the first's matrix (its own, for two arms of one matrix); a
flush holds the key once, the run every line names. As the run starts,
each matrix gets a copy of the line of each of its jobs that it lacks
(none of the job's id and key) and a matrix, in the run or not, has of its
key: with the matrix's own id, arm, commit and key, and `from` the matrix
whose job ran; the copy points at the same data, which isn't copied. The
run is named for its matrices, their names sorted and joined with "+"
(past EC2's 256-character tag value, the first's, "+<n>more-" and a hash
of them all), and keeps its own files (the list of its matrices, the
canary's trace, SSH host keys, --local's worker) in target/sim-farm/<run>/,
which for one matrix is that matrix's state. Each matrix's farm.log gets
the whole log.

A test job is expected to take the mean wall of the latest 64 earlier
rows of its test and environment, seeds aside, here in any matrix
(another arm's too; code and instance types change what a job takes);
else of its matrix's cell, the rows whose environment is the matrix's
[env] under the job's arm's settings but for its axes and what [[derive]]
sets (another value of an axis), else whose environment has that among
other variables (a knob it doesn't name); else, once some have run, the
mean of its matrix's jobs this run; else a minute. target/sim-farm/walls.jsonl
holds the test, environment, wall and time of every test row but those
with `from` (each run of a job once). A row that ran strims-sim's 1 ms
step (STRIMS_SIM_TICK_US, else from before 2026-11-24 05:42 UTC or of a
commit without c22e1da96) times a job of the 250 µs step at its wall
times a factor of its wall per simulated minute, 1.3 at 10 s or more up
to 2.4 at 0.6 s or less (step_factor), and a 250 µs row a 1 ms job over
it; a test and environment with 8 rows of the job's step is timed by
those alone. Each run first takes in what the matrices' index.jsonl
have added since (walls-read.json keeps how far). The queue runs the
longest jobs first, and before them those no earlier row times, which may be long, so a run
ends on short jobs; jobs expected alike keep their matrices' order.

Work is in seconds of a slot of the CPU generation with the most rows
here (c7a, m7a and r7a run one CPU; the generation is the family but its
letter), and a slot of another does its generation's speed of it: fitted
from the rows of configs (commit, test, and environment but seeds) that
ran on several generations, as log wall = the config's term plus the
generation's, over walls of 5 s or more, and pulled toward 1 for a
generation of few rows (100 rows of no difference weigh against it). A
generation no row times counts as 1. Walls are taken at that speed for
the expected ones, and an instance's capacity is its slots times its
speed. A run logs the speeds before its best pools.

- Test jobs' instances run one job per physical core, fewer if memory
  binds (the largest slot_mem_gib of the run's matrices each, and 4 GiB
  for the system). The candidates are the x86 types of --families from
  8xlarge up to --max-instance-cores (64) cores, in each of the run's
  regions (AWS, below) in the zones its VPC's public subnets cover. A pool
  is a type in a zone, and the pools of every region are ranked as one,
  by spot price per unit of work it would fill (its slots times their
  speed, below), then by the quota's vCPUs per slot (an SMT core costs
  two): the cheapest pools anywhere fill first, and a run goes on to
  dearer ones, in its region or another, only as the cheaper ones are
  full or out of capacity.
- A run launches slots for its work, not its jobs. An instance's boot
  (launch to its canary passed, most of a minute: this run's mean, else
  that of the last runs in costs.jsonl) is billed and runs nothing, so a
  slot is worth launching only for enough work. With B the boot and k
  --work-per-boot (2), the run wants as much new capacity (slots times
  their speed) as the work left (the queued and waiting jobs' expected
  walls, and half theirs for the jobs out), less what its instances will
  have done (1 + k)B from now (a booting one's from when it should be
  ready), would keep busy for kB: a new instance spends at most 1/(1 + k)
  of its time booting. It launches no more slots than jobs, and no
  instance of twice the capacity it wants or more unless it has none. A
  tick launches all it wants at once (up to 32), so a run's first fleet
  boots together.
- An instance with nothing assigned is terminated once nothing is queued
  or waiting: a booting one the run launched at once (an adopted one boots
  to the jobs and data an earlier run left it, and stays), and a ready one
  once its data has landed (below; it's asked to flush first). A new
  instance takes only queued jobs, so none is launched then either; a job
  queued again later (its instance lost, or its data) is launched for as
  any queued one is.
  While jobs wait on rows, booting and idle ones go once nothing is
  queued, the busy instances should finish the run within RETIRE_WITHIN_S
  (the busiest's own jobs, and what waits on rows over them all) and the
  run wants no more capacity: a spot interruption gives about that much
  notice to an instance's jobs, so no spare need stay for them. An
  instance terminated as it boots counts as no failed boot.
- An instance keeps its test jobs' tables (worker.py's store) and uploads
  them in rolling flushes as it goes, each a few large zstd Parquet files
  under S3 prefixes it alone can write: one presigned POST policy each for
  sim-data/<run>/<instance>/ and sim-samples/<run>/<instance>/ (the reads
  and forecast logs),
  signed at its boot with this host's credentials (s3sign.py) to expire
  --hours and 30 minutes after its launch. A generation closes at
  --rotate-mb (sized so one exports and uploads within a minute from the
  farthest region), when the controller asks for a flush, and at the end
  of its --hours (10 minutes before its shutdown). A job counts as done
  once its row comes back, but its index lines are written, and its
  result acked, only once its flush has landed (the sync tells, or else
  the flush's manifest in S3); the jobs of an instance that's lost with
  flushes not landed are queued again. The run ends once every flush has
  landed, and pulls nothing: `hack/sim-db/simdb.py pull` (or suite.py)
  copies a run's data into the cache when a query wants it.
- Each region has a spot quota of its own. A region's budget is its quota
  less the spot vCPUs it counts there outside this run's instances (those
  shutting down count too), at most --max-region-vcpus; the run's
  instances in every region together have at most --max-vcpus. No pool
  takes more than half of what the run may have in its region. A region's
  budget is read again every 2 minutes while the run wants more
  instances; a quota error there holds it at what the run has in it until
  then, and the run launches in the others meanwhile. A pool out of
  capacity, that took an instance back (a spot interruption) or whose
  instance's boot failed (below) is skipped for 10 minutes; one whose
  instance booted slowly, too, but is launched in still when no other
  pool fits.
- Instances are one-time spot instances, tagged strims-sim-farm=<run>,
  that terminate when they shut down. Each shuts itself down after
  --hours (6), and its worker powers it off after --idle-minutes (15) with
  nothing to do and no word from the controller, so a controller that
  dies costs little. `down` terminates them; `status` and `down` given a
  matrix act on every run that includes it, and `down --run RUN` on the
  run of that name alone. Both look in every region the run could have
  used (AWS, below).
- An instance boots on a thread of its own from its launch, waiting on
  no sync: it polls for its address until it's running, then for SSH,
  uploads the worker and the binaries, starts the worker, and a new
  instance of test jobs then runs the canary (polled a second apart): the
  first matrix's first job that waits on none, with its [canary]
  overrides, also run here. A different trace means the binaries don't
  reproduce across hosts, and the run stops. The instance logs its boot's
  steps when it's ready: running with an address, SSH answering, its
  worker started, ready, each after its launch. One whose boot fails (not
  running or no SSH within 10 minutes, its setup failed, its canary's
  sync kept failing) is terminated and its pool skipped for 10 minutes;
  one whose boot passes, but took over three times, and a minute over,
  the median boot of the run's other pools' instances, keeps its jobs,
  and its pool is skipped for 10 minutes, unless no other pool fits; a
  boot there that isn't slow lifts the skip. Failed boots of two types
  in a zone skip every pool of the zone, in two zones of a region every
  pool of the region, and of a type in two regions the type in every
  region, each counting those of the last 22 minutes (a skip's 10, a
  boot's 10, and 2 for the relaunch and the boot's last SSH try) since
  one last passed there (a zone, region or type that holds every pool of
  the run, all of those since one passed); a boot that passes there
  lifts those skips (its pool's own stays). A pool, zone, region or type
  that fails again once its skip lapsed, none passing there between, is
  skipped twice as long as it last was (10, 20, 40 minutes...). The
  run's instances up keep their jobs, and the queued ones go to the
  pools not skipped. Launches wait only for what no one scope explains:
  failures since one of the run's boots last passed in three pools or
  more, in two regions and of two types, or in three pools (every pool,
  if fewer) and skipping every pool (as in a run of one region or one
  type, whose region or type is skipped only then): what fails every
  boot (the image, the binaries, user-data, SSH). Two bad pools hold
  nothing, however many boots a wave launched in them. The run then
  launches no more until one still booting passes (or, the second way,
  the skips lapse), its instances up running what's left, and with none
  up or booting it stops, its jobs undone. An adopted instance's boot
  counts towards none of this: an earlier run launched it.
- Every 15 s the controller syncs each instance over SSH (worker.py
  sync), every instance at once over its master connection (opened at
  its boot), at once when an instance's boot ends, and again at once each
  one with room once the jobs it finished are taken off. A sync fills the
  instance's free slots, and queues jobs behind them: up to three ticks'
  worth of expected work per slot (as the loop's ticks measure, 45 s at
  least; a running job counts half), but no more work than the
  instance's share of what's left. A job longer than that stops it once
  the run has less than twice the job's length left: queued behind
  others, it would start late and could end the run late. It stores the
  rows that came back (one fsync'd append a file at each tick's end), and
  acks them on the next sync.
- A controller that stops short (an exception, ^C, a SIGTERM such as a
  timeout's, or a stop of its own: a canary that differs, boots that keep
  failing) winds down before it terminates anything: its instances
  that hold data or run jobs take no more, kill the running jobs that
  can't end within 20 s, and flush what they hold as on an interruption
  notice, and it syncs them (every 5 s) until their flushes land, 2
  minutes at most, a flush not seen to land then looked for in S3. A
  stored job's index line waits for its flush in its matrix's
  pending.jsonl too, so one a controller that died hard left (an
  instance it left flushes once idle) goes into the index at the next
  run of the matrix, once its flush is in place.
- An instance that is gone or fails SSH for 3 minutes is terminated, and
  its jobs go back to the head of the queue. One with a spot interruption
  notice is left for AWS to reclaim (AWS bills nothing for a spot
  instance it interrupts in its first hour, and by the second for one the
  run terminates), and terminated only if it's still running 5 minutes
  later. One of test jobs takes no more jobs and gives back at once all
  it holds but the running ones expected to end within 20 s (its queue
  drops those not started, and its worker kills the running ones and
  sends them back as `requeue`, which spends no attempt), while its
  worker flushes and uploads what it holds, all within 90 s of the
  notice; until the notice's time it syncs on (every 5 s while one
  drains), and at that time what's left goes back to the queue, its
  flushes not landed checked in S3 first. A testbed instance that holds
  no finished runs at the notice is lost at once, its jobs back to the
  queue. One holding some whose out dirs are still to come (below) or
  whose flushes haven't landed drains: it gives back what else it holds
  but a running run expected to end within 20 s, as one of test jobs
  does, and is lost once it holds nothing, or at the notice's time. One
  whose store broke (sync's store `broken`: its folds kept failing, or a
  thread of it died) drains the same way,
  testbed or not, while its worker gives back what it holds and ends
  itself once its results are taken and its flushes are up: it is lost
  when its worker has ended and it holds nothing, or terminated at its
  worker's `ending` (BROKEN_WAIT_S at most), what it still holds back to
  the queue; one with a spot notice too is AWS's at the notice's time.
  Costs count an interrupted instance as unbilled until it
  ends, and after only if it ended as a spot termination
  (Server.SpotInstanceTermination; an AWS FIS interruption ends as the
  user's). Runs are deterministic, so a reissued job must print the same
  row: a job whose row arrives twice is compared on its trace and,
  where both rows carry it, reads_hash (a digest of the
  viewers' reads, which a change to readers alone moves without the
  trace), and --verify N (2) runs N jobs of each matrix (the first by
  id, of N keys) twice on purpose, on different instances: one whose row
  came from another matrix runs once more, against that row, which checks
  it on today's instances (the binaries take libm from the image). A job that
  fails twice is recorded in failures.jsonl, not the index, and dropped.
- A job that waits goes to the head of the queue once the job it waits
  on has a row, and fails for good when that job does. Waiting jobs count
  towards the instances the run wants, and keep them from being retired.
- Once the queue is empty, instances with nothing left to run are
  terminated; until then they take the next matrix's jobs. However the run
  ends (done, ^C, SIGTERM or SIGHUP, or an error), it terminates the
  instances it has, each in its region, then finds its tag in every region
  it could have used and terminates what that turns up (an instance whose
  launch never answered), but those AWS is reclaiming. A signal during a launch waits for the launch to
  answer, so its instance is tracked, and a second signal doesn't cut the
  cleanup short. With --keep an interrupted run leaves its instances; a
  rerun of the same matrices, in any order, finds them by tag in those
  regions and adopts their jobs. A run that ends with jobs left undone
  logs how many, last. One interrupted (^C, SIGTERM, SIGHUP, `farm.py
  stop`) exits 130; one that stops of its own (a canary that differs, SSH
  refusing the key, boots that keep failing) exits 1, its reason on
  stderr, and terminates its instances even with --keep; one that crashed
  exits 1 too; one done exits 1 if a job failed or a row mismatched, else
  0.

A run's process holds the run's lock, an exclusive flock of
target/sim-farm/live/<run>.pid, from before its builds until it exits, and
writes there its PID, its start time (/proc's, which a later process given
the PID doesn't share), its command line and checkout: a second run of the
same matrices exits naming the first before it builds anything. The lock
is apart from the run's state, whose dirs appear only once its builds are
done (simlab.suite.farm_started reads one as the run started). A
run is live while a process holds its lock, tried without waiting: a file
no process holds is a run that ended, whatever PID it names. status lists
the live runs (given a matrix, those that include it). stop TARGET sends
one SIGINT to the one live run that is TARGET (a run's name) or includes
it (a matrix), once its lock's PID is alive, started when the file says,
and runs farm.py run; when several live runs include TARGET it lists them
and signals none. It then prints the run's log until the lock is let go
(--no-wait returns at once), and lists the instances still tagged with the
run's name, which `down --run RUN` terminates: stop terminates none, the
run's cleanup does. A run takes SIGINT from its start, though started
where it's ignored (a non-interactive shell's background job). A signal
before the run starts a host (its builds, its canary) stops it at once,
with nothing to clean up; one once its setup starts a host (--local's
worker, the instances it adopts) waits for the setup to end, then stops
the run through its cleanup, as one in its loop does.

--local runs the jobs here instead, --slots at a time (default half the
cores), with no AWS: for small matrices and for measuring one job. Its
flushes go straight into the cache (hack/sim-db's farm/<run>/local/...)
rather than to S3. Testbed jobs run here one at a time.

What a run costs is its instances' spot prices, plus each one's public
IPv4 address and root volume, from its launch call to its terminate call,
a minute at least, as EC2 bills them, and nothing for one AWS reclaimed in
its first hour. A test run logs its estimate before it launches: its jobs
and expected work, the instances it would launch for that in the
cheapest pools if each had capacity, and its wall time and cost: the
model's (a boot, then the work over their capacity or the longest job,
whichever is longer, and two syncs, for those instances), times the
median of what the last 5 runs that stored a row took over their model's,
which covers what it leaves out (the syncs' latency, waves of jobs, the
end).
`estimate` prints that for a run's matrices and options without building
or launching anything, a testbed run's too (below): run it with --regions and without to see what
more regions buy. With --json it prints the estimate as one JSON object
(Run.estimate's: jobs, have_rows, timed, work_slot_h, boot_s, instances,
slots, slots_by_region, model_wall_s, model_cost, past_runs, wall_s,
cost, s3_cost, and `taken`: each job with rows, {matrix, id, arm, commit,
key, line}, `line` the line it takes, {matrix, id, arm, commit, key, src,
at, from} as that matrix's index has them; a testbed run's also
host_wall_s, host_cost, fetch_bytes, downlink_bytes_s, downlink_runs, downlink_wall_s, downlink_set and
egress_cost), and its text and log on stderr. Once it's done a run
logs what it took (launch to finish), what it cost, per 1,000 jobs and
as instances booting, running jobs (their walls) and idle, and each
region's mean boot, and adds that, when its controller began (`began`),
its estimate, and each instance AWS interrupted (its id, type, zone,
launch, notice and how it ended, which the run asks once more as it ends),
and of a testbed run the out dirs it fetched here (`fetches`, their
`fetch_bytes`, and `fetch_active_s`, the seconds any was under way), as a
line of target/sim-farm/costs.jsonl.

A run's S3 use goes to target/sim-farm/s3.jsonl (S3_LEDGER) as it goes,
priced by the bucket region's list prices (S3_TIER1 and the rest):
- the controller's requests, a line a tick that made some: a HEAD for
  each binary and an upload of each the bucket lacks (a request, or past
  CLI_PART a part each and two more), the presigned GET of each binary by
  each instance's boot (with its bytes, which cross regions from one
  outside the bucket's), and the GET of each manifest it checks;
- each instance's POSTs (its worker's count by flush, every attempt, the
  bytes sent and those stored, a lost one's landed flushes by their
  manifests), a line each time its count grows: its running total, so a
  controller that restarts counts none twice;
- each pull of the run's data to this host (hack/sim-db/simdb.py's): a
  LIST a thousand keys of a prefix, a GET a file (a part each past
  CLI_PART), and its bytes, out to the internet; a pull after the run
  adds its line to the same run.

A run's end logs its S3 since its controller started, and its costs.jsonl
line holds it (`s3`): the matrices run again later share the run's name,
and each run's line holds its own. `status MATRIX` shows the S3 of each
run name of the matrix, every run of it.

spend reads what the farm has spent from the matrices' farm.log files:
each run once (each of its matrices' logs holds all of it), and its
running cost at each status line from its start, and S3's from its ledger,
on the day of each line. It prints each local day from the first run to
the last, with the day's spend on EC2, on S3 and on egress (the testbed
runs' out dirs fetched here, on the day each run ended, at
EGRESS_USD_PER_GB), its runs and the one that spent most on EC2, then the
totals, and S3's requests and bytes. A testbed run's egress is its
costs.jsonl line's `fetch_bytes`; one whose line records none, or that has
none, is unknown: left out of the sums and counted, and its day's egress
marked "?". Neither egress nor S3's bytes out to here deduct AWS's free
100 GB a month, which the account shares and spend can't see. A run's first line is the date it
started, as the log's times are local times of day; a run without it is
dated by the first row one of its instances wrote, and a run with neither
is left out and counted. A run whose matrices' state is gone
isn't there, but for those costs.jsonl lists, taken as spending evenly
from the first launch to the end. --csv DIR also writes runs.csv (a run a
row: name, start, end, cost, instances, the logs it's in, whether it came
from farm.log or costs.jsonl, its S3 cost, Tier1 and Tier2 requests,
and bytes across regions and out to here, and its egress bytes and cost,
blank when unknown) and steps.csv (each run's running cost
at each of its status lines), times in UTC. Like the run's own figures
these are estimates, not what AWS bills, whose days are UTC.

A testbed matrix (kind = "testbed") runs hack/testbed/run.sh as a black
box: `run.sh <out dir>` with the job's environment, real nodes in Docker
containers in real time. Its jobs are its arms by its axes by `repeats`:

  kind = "testbed"
  repeats = 3                   # job ids hash the repeat; more adds jobs
  host_cores = 4                # an instance's physical cores, exactly,
  host_mem_gib = 8              # and at least this memory (default 0)
  sources = ["crates", ...]     # an arm's source (default as for tests;
                                # hack/testbed is always in it)
  paired = true                 # the default (below)
  cell = "star-15-10"           # the suite cell its runs stand for (below)
  knobs = {STRIMS_SIM_ARRIVALS = "trickle"}  # more twin knobs (below)
  [repeat_env] JOINS = ["1:3.172 2:9.604 3:14.051", "1:5.338 2:6.917 3:18.260"]  # repeat r's, the r-th
  [build]     commands = ["cargo build --release ..."]
  [artifacts] NODE_BIN = "$CARGO_TARGET_DIR/release/examples/testbed_node"
              TABLES_BIN = "$CARGO_TARGET_DIR/release/examples/testbed_tables"
  [files]     TOPOLOGY = "mesh3"
  [arms] [env] [axes]           as above, an arm a git ref alone (below);
                                no [report] (below)

build runs the commands with bash in the arm's worktree, under
target/sim-farm/build.lock and with a test arm's CARGO_TARGET_DIR and
CARGO_INCREMENTAL (above; in target/, an arm's build would also replace
the example run.sh finds by default), and STRIMS_ROOT at this checkout.
It packs the worktree's hack/testbed and each artifact (a file or a
directory at a path in the worktree, where $VAR and ${VAR} take the
build's environment), with its stamp (artifacts/<VAR>.stamp, from the
arm's hack/testbed/stamp.py where it has one, which run.sh checks before
a run with browsers), into the arm's bundle,
target/sim-farm/bin/testbed-<hash>.tar.gz, which
hashes the arm's source, the commands and the artifacts. A host runs
run.sh from the bundle's hack/testbed with each artifact's variable set
to its path there, and each [files] variable (a file relative to the
matrix, the same for every arm, whose path may name the job's variables
as ${VAR}: "topologies/mesh6-v${VIEWERS}") to the host's copy. A job's id
hashes its source, build, files, environment and repeat, and its cell and
knobs where the matrix names them. [repeat_env] gives each repeat its own
value of a variable: repeat r (from 1) takes the r-th of each list, which
its id hashes as the rest of its environment (a tier's trickle arrivals,
JOINS, drawn apart for each repeat as its twin's seeds draw theirs); a
list shorter than `repeats` is an error.

With a TABLES_BIN artifact (strims-sim's testbed_tables), a host writes a
finished run's tables as a sim run writes its own (strims-sim's testbed
module: `testbed_tables <out dir> <out dir>/tables`, with `--knob` for
each of `knobs`, the twin knobs a run's settings don't give) and folds
them into its store as a test job's (worker.py), so they flush to S3 and
`simdb.py pull --run RUN` brings them into the cache: each run a job of
sim `testbed` and test calibration_star, its key, env (its twin's knobs)
and row testbed_tables' (with the host's numbers below), its cell the
matrix's `cell` (else the matrix's name; the index names it again by the
run's knobs, simlab.testbed.cell_sql, as it names a local ingest's), its
arm the job's, its commit and binary_sha256 its arm's commit and bundle's
sha256, and its seed its repeat, so a run pairs with its twin's seed of
that number; a farm run's testbed runs are an experiment, farm/RUN. The
run needs the S3 bucket then, as a test run does. A run whose tables
testbed_tables can't write (one with a node that never ran) fails, and
is run again, as a failed job is.

An arm whose tree has strims-wan's testbed_link example (run.sh's parser
of its link specs) also builds it and packs it as the artifact LINK_BIN,
unless [artifacts] gives LINK_BIN, so the bundle's run.sh parses its
specs with its own tree's parser. One whose tree has run.sh's samplers'
sources (hack/testbed/tcsample.c, sssample.c) builds them (gcc -O2
-static) as TCSAMPLE_BIN and SSSAMPLE_BIN the same way: a host has no
gcc to build them with.

A trace link class (run.sh's SEED_LINK, VIEWER_LINK or LINKS) runs on a
local testbed alone: its tracelink and trace files don't reach a host, and
a testbed matrix that gives one fails.

Testbed runs are real time, so nothing checks that they reproduce: no
canary, no --verify, a reissued job just runs again (a job's second
result is dropped), and a job is done only by a row of its id in one of
the run's matrices (no key in the row index, no reuse by key: a stored
run's row names its tables' key, `key`, and source, `src`, as a test
job's index line does, written once its flush has landed). Instances are the --families types with host_cores
cores, one job at a time each, and of one type where it has capacity:
the type of the run's first launch comes first in every zone of every
region. Docker is set up at boot, and the link check each arm's bundle
renders here (its hack/testbed/linkcheck.sh, run as a host runs run.sh)
loads the modules the arm's links take and builds each of its link
classes' trees on dummy devices; a host that fails is dropped with its
log, as one that fails to boot. An arm whose bundle has none (a commit
from before it) is said to go unchecked. A host runs a testbed job once no container named
tb-* (run.sh's) is running.

A testbed run's estimate prices it as run launches it: a host per group
(the jobs that go to one instance together, below) where the budgets have
room, of the type the first launch takes (the cheapest) wherever that
type's pools have room, a slot each, each from its boot (the last testbed runs', costs.jsonl) to
its last job's end; the groups go to the hosts longest first, each one's
jobs one after another. A job is expected to take the mean wall of its
matrix's earlier runs of its environment (rows.jsonl, each repeat's
[repeat_env] values aside: walls.jsonl holds test rows alone), else
run.sh's own timing (testbed_model_s): its containers' lead (8 s, 1.5 s
a node past four, and with a browser 20 s and 1 s a browser more), the
stream's SECS and its 15 s tail, TABLES_S for its tables with a
TABLES_BIN, and on a host's first job its images' build (IMAGES_S). It
says how many jobs each way timed, and scales by what the last testbed
runs took over their estimates, as a test run's does. The out dirs come
back over this host's downlink, which bounds the wall and bills the hosts
that wait on it (testbed_estimate): a job's tarball is expected to be as
big as its matrix's earlier fetches of its environment, else its
viewer-seconds at the recorded fetches' bytes per viewer-second, else at
FETCH_BYTES_PER_VIEWER_S, and they come at the median rate of the last
testbed runs' fetches, else DOWNLINK_BYTES_S. Their bytes are egress, a
line of the quote of its own; the quote says which of its walls the
bound set.

With `paired`, the jobs of one environment and repeat, one per arm, go to
one instance together and run there one after another, the arms' order
rotated a place per repeat and per environment (A B, B A, A B, ...), so
what differs between hosts hits every arm alike and runs compare within a
host. An environment's arms each go first equally often only when its
repeats are a multiple of the arms (3 repeats of 2 arms put one first
twice). A comparison takes as many runs'
time as it has arms; paired = false sends every job its own way. A
testbed arm is a git ref, with no settings of its own: the jobs of a
group are its arms' runs of one environment, which the group hashes.

A finished run's out dir comes back to target/sim-farm/<matrix>/runs/<id>/
(packed on the host, as root if the worker can't read it), a few runs at
a time (FETCH_THREADS) beside the syncs, which don't wait for them: its
host holds the run, taking no next group and not retiring, until it's
here. It comes as runs/.<id>.<host>/, moved into place once the run is
stored, so a fetch that ends after its host was lost puts nothing where
the run's next host's goes: a run whose host is lost before its fetch
ends runs again, and one whose fetch ended since its host's last sync
is stored as the host goes (a notice's time, a wind-down's end). A
fetch that fails starts again a tick on, and one that
fails FETCH_TRIES (5) times fails the run. A run's out dir no
controller stored (its host gone) and fetches cut short are cleared as
a run starts, but a kept host's (--keep), which reports its runs again.
Its row records its arm, commit, environment, repeat, group (the jobs
that went to one host together) and order there, the instance (id, type,
zone, CPU model, kernel, Docker version), when it started, its wall time
and exit, its tarball's bytes and the transfer's seconds (fetch_bytes,
fetch_s), and in `row` the host's numbers: wall_s, the host's steal and
busy shares of CPU time over the run (steal_pct, busy_pct), steal's worst
10 s (steal_peak_pct), the 1-minute load's mean and max (load_mean, load_max),
and node-<i>.jsonl's line counts (node_lines, node_lines_min). A run that
leaves no node-<i>.jsonl fails. rows.jsonl is the farm's bookkeeping
(which jobs are done, the walls an estimate takes): a testbed run's
results are the lake's. report of a testbed matrix names the farm runs
that hold its runs' tables, each the lake's experiment farm/RUN once
`simdb.py pull --run RUN` and `simdb.py index` take it in, its rows with
the host's numbers (worker.lake_row: `_steal_share`, `_load_max`, ...),
and counts the runs without tables (a matrix without TABLES_BIN), which
are their out dirs alone; it takes no --where or --group.

run.sh's images pull their bases from Docker Hub, whose anonymous limit
counts pulls per address. Each instance has an address of its own, so
instances don't add up against it; one that comes with an address over
the limit fails its builds, and its jobs go to other instances, failing
for good the second time.

AWS: the aws CLI's credentials (its default profile, or the config
file's). A run launches in the regions --regions names, else the config
file's aws_regions, else the aws CLI's one region ($AWS_REGION, or the
profile's), and every call names its region. A call that fails
transiently (no answer, a throttle, a service-side error) past the CLI's
own 5 attempts is tried again after 2, 5 and 15 s (aws_cli), but for a
launch's throttle, which backs the region off for a minute at once; a
launch that still fails so backs its region off for 10 minutes, from
its failure. A failed launch that may have gone through (a try
unanswered, or a last answer that throttled or failed on the service's
side, which may follow an attempt that went through) keeps the instance
its client token finds, then or at one of its region's budget readings
(every 2 minutes) over the next 10 (LOST_LAUNCH_S), which list the
region's spot instances anyway; one found once the run wants no more,
while launches are held for failed boots, in a pool they skip, or with
no room for it in its region's budget, --max-vcpus or its pool's share
is terminated. In each region, the farm needs subnets that map public
IPs on launch; on first use there it imports the key pair and creates
the security group, and each run finds that region's Ubuntu image and
spot quota. target/sim-farm/regions lists every region the farm has
launched in from this checkout: status, down, and a run's adoption and
cleanup look in those too, so an instance in a region since dropped from
the config isn't missed. report reads only local files. The user needs,
in each region,
ec2:RunInstances (spot, with tags on launch), ec2:TerminateInstances on
tagged instances, ec2:ImportKeyPair, ec2:CreateSecurityGroup,
ec2:AuthorizeSecurityGroupIngress, the Describe calls for instances,
images, key pairs, security groups, subnets, instance types, type
offerings and spot prices, and servicequotas:GetServiceQuota. SSH uses
--ssh-key ($STRIMS_FARM_SSH_KEY, the config file's ssh_key, or
~/.ssh/id_rsa), whose .pub is imported as the key pair
strims-sim-farm-<file name>; it must work without a prompt (no
passphrase, or loaded into ssh-agent). The security group strims-sim-farm,
in the VPC of each region's public subnets, admits SSH from this host's
public address.

A run of test matrices needs --s3-bucket (the config file's s3_bucket and
s3_region): its instances' data goes there (above), and it puts its
binaries in the bucket under bins/ by their sha256s (those not there
already, the pinned DuckDB CLI among them) and each boot fetches them by
URLs this host signs for an hour, checking their sha256s, rather than
over this host's uplink, which every boot shares; a failed fetch copies
them over SSH as without it. The user needs s3:PutObject and
s3:GetObject on arn:aws:s3:::BUCKET/bins/*, sim-data/* and sim-samples/*
and s3:ListBucket on the bucket for those prefixes (a missing key then
reads 404), with long-lived keys (a policy signed with a session's dies
with the session); the instances need no role. Lifecycle rules expire
bins/ after a day (S3's least), and sim-data/ and sim-samples/ after a
week.

What's particular to the person running the farm goes in
hack/sim-farm/config.toml, which git ignores; flags and the environment
override it. The config and target/sim-farm are the main checkout's, also
for a worktree's farm.py (whose worker.py and modules still go to its
instances): its runs reuse, time and price by the farm's state, and
add to it.

  ssh_key = "~/.ssh/id_rsa-me"
  aws_profile = "farm"          # else $AWS_PROFILE, or the CLI's default
  aws_region = "us-west-2"      # else $AWS_REGION, or the profile's
  aws_regions = ["us-west-2", "us-east-2"]  # several, instead
  s3_bucket = "my-farm-bucket"  # binaries by presigned URL
  s3_region = "us-west-1"
  [run]                         # defaults for run's options
  max_vcpus = 128
  hours = 4
"""

import argparse
import base64
import collections
import concurrent.futures as cf
import contextlib
import csv
import dataclasses
import datetime
import fcntl
import gzip
import hashlib
import itertools
import json
import math
import os
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import traceback
import urllib.request
import uuid
from collections.abc import Collection
from pathlib import Path

import worker

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
# fields.toml's names (simlab.vocab, stdlib alone): a matrix's row fields
# read by their current names.
sys.path.append(str(HERE.parent))
from simlab import vocab  # noqa: E402


def main_checkout(root: Path) -> Path:
    """The checkout whose config and target/sim-farm the farm keeps: the
    main one, which a worktree's git common dir is in."""
    try:
        common = subprocess.run(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
            cwd=root, check=True, capture_output=True, text=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return root
    return Path(common).parent


MAIN = main_checkout(ROOT)
CONFIG = MAIN / "hack" / "sim-farm" / "config.toml"
FARM = MAIN / "target" / "sim-farm"
BIN = FARM / "bin"
# Every farm build's target dir, which nothing else builds in, and the lock
# it builds under (`building`).
CARGO = FARM / "cargo"
BUILD_LOCK = FARM / "build.lock"
# Every region this checkout's farm has launched in, a line each: status,
# down and a run's adoption and cleanup look there too.
REGIONS = FARM / "regions"
TAG = "strims-sim-farm"
UBUNTU_OWNER = "099720109477"
UBUNTU_IMAGE = "ubuntu/images/hvm-ssd-gp3/ubuntu-resolute-26.04-amd64-server-*"
SPOT_QUOTA = "L-34B43A08"
FAMILIES = "c6a,c7a,c8a,m6a,m7a,m8a,r6a,r7a,r8a,c6i,c7i,c8i,m6i,m7i,m8i,r6i,r7i,r8i"
TICK = 15
SSH_GRACE = 180
POOL_BACKOFF = 600
# An instance not running, or not answering SSH, this long after its launch
# has failed its boot (bootstrap).
BOOT_TIMEOUT_S = 600
# A launched instance whose boot fails skips its pool for POOL_BACKOFF, as
# one AWS takes back does. Failed boots of BOOT_SPREAD types in a zone skip
# the zone, in BOOT_SPREAD zones of a region the region, and of a type in
# BOOT_SPREAD regions the type, each counting those of the last
# BOOT_WINDOW_S since one last passed there: a second wave, launched once
# the first's skip lapsed, fails a boot timeout after its launch, and
# BOOT_LATENCY_S covers the tick it waits to launch, the launch, and the
# last SSH try's 30 s that the timeout ends. A scope that fails again once
# its skip lapsed, with none passing there between, is skipped twice as
# long as it last was. Launches wait while the failures since the run's
# last passing boot are in BOOT_POOLS pools across BOOT_SPREAD regions and
# BOOT_SPREAD types, which no one scope's skip explains, or in BOOT_POOLS
# pools (every pool, if fewer) and skip every pool: what fails every boot
# (the image, the binaries, user-data, SSH); a zone, region or type that
# holds every pool of the run is skipped only on that too. A bad pool fails
# each boot there, however many a wave launched in it, so two bad pools
# hold nothing, and in a run of one region skip only themselves. With none
# up or booting while launches wait, the run stops.
BOOT_SPREAD = 2
BOOT_POOLS = 3
BOOT_LATENCY_S = 120
BOOT_WINDOW_S = BOOT_TIMEOUT_S + POOL_BACKOFF + BOOT_LATENCY_S
# A launched instance whose boot passes, but took over SLOW_BOOT times the
# median boot of the run's other pools, and SLOW_BOOT_S more, skips its pool
# for POOL_BACKOFF, as one out of capacity does: it bills its boot, and a
# pool that boots slowly does so boot after boot (minutes, where others take
# a minute). Under SLOW_BOOT_S more costs little, whatever the ratio.
SLOW_BOOT = 3
SLOW_BOOT_S = 60
THROTTLE_BACKOFF = 60
PRICE_REFRESH = 600
BUDGET_REFRESH = 120
# A failed launch that may have launched all the same (AwsError.token) is
# looked for by its client token at each budget reading of its region
# (Run.read_budgets) until one finds its instance or one begun LOST_LAUNCH_S
# after the failure misses it. EC2's describes lag its launches by seconds,
# a few minutes at worst (its eventual consistency), so a reading that late
# finds none because there is none, or because it's gone already; five
# readings fit in the window. A reading that fails ages nothing: the outage
# that lost the launch's answer can outlast the window. What a dropped
# token's instance would have been is the tag sweep's (Run.terminate_all),
# or its user-data's shutdown at --hours.
LOST_LAUNCH_S = 600
SYSTEM_GIB = 4
# What a job is taken to need, in seconds of its slot, when no row says,
# and an instance's boot (launch to its canary passed) before any is
# measured.
DEFAULT_JOB_S = 60
# A testbed job that no earlier run times (testbed_model_s): what its
# tables take on top of run.sh (testbed_tables, a few seconds a node), and
# a host's first run's image builds, native and with a browser (cached
# after: earlier native runs' first jobs took 10 s over run.sh's timing).
TABLES_S = 15
IMAGES_S = {"native": 10, "browser": 60}
DEFAULT_BOOT_S = 75
# The work, in seconds per slot, an instance's queue holds: enough to last
# PREFETCH_TICKS of the loop's ticks as it measures them (a tick whose work
# outlasts TICK starts the next late), and PREFETCH_S at least.
PREFETCH_TICKS = 3
PREFETCH_S = PREFETCH_TICKS * TICK
# The concurrent syncs: every instance's in one wave.
SYNC_THREADS = 64
# The testbed run dirs fetched at once. They share this host's downlink:
# all at once, each would take as long as all of them, and every host would
# wait for the last before it takes its next group or retires; a few at a
# time, each comes back in turn. Several, as one stream from a far region
# fills only part of the link.
FETCH_THREADS = 6
# A failed fetch starts again a tick after the sync that finds it failed,
# not at the next (another fetch's end, a boot): one that fails fast would
# take every sync. One that has failed FETCH_TRIES times fails its run, which runs
# again as any failed run does.
FETCH_RETRY_S = TICK
FETCH_TRIES = 5
# What AWS bills a GB (2^30 bytes) out of EC2 to the internet: the testbed
# out dirs fetched here. The AWSDataTransfer price list S3_INTERNET_GB
# cites, the first 10 TB a month out to the internet, $0.09 from each of
# the farm's regions. AWS's free 100 GB a month is left out: the account
# shares it across its services and regions, and the farm can't see what
# else took it.
EGRESS_USD_PER_GB = 0.09
# This host's downlink, in bytes a second, while no testbed run has
# recorded its fetches (past_downlink): about what testbed-r6b's 96-job
# run's fetch windows moved, 42 to 47 MB/s.
DOWNLINK_BYTES_S = 45e6
# A testbed job's out dir in bytes per viewer-second (VIEWERS times SECS)
# while no fetch has recorded its bytes (testbed_bytes): that run's,
# about 350 MB for a 31-viewer run of SECS 70 with PCAP. Those are the
# out dirs' sizes here; their tarballs, which gzip shrinks by about a
# fifth, cross the link, so it errs high.
FETCH_BYTES_PER_VIEWER_S = 350e6 / (31 * 70)
# How long an instance's master SSH connection outlives its last use.
CONTROL_PERSIST_S = 300
# How long a binary's presigned URL lasts (a boot signs its own).
BIN_URL_S = 3600
# The instances a tick may launch, at once.
MAX_LAUNCHES = 32
# What of a spot interruption's 2-minute notice an instance's jobs get
# before it uploads (worker.py's NOTICE_FINISH_S, and its flush within
# 90 s). Once nothing is queued and the busiest instance's work, and what
# waits on rows over the busy ones, fits in it, an idle or booting
# instance is terminated: no spare need take an interrupted one's jobs.
RETIRE_WITHIN_S = 75
# A job's index line is reused while S3 still holds its data (a week):
# for a day less, which leaves a run's data a day to be pulled.
RETAIN_S = 6 * 86400
# A generation of an instance's store closes at this size: one exports and
# uploads well within a minute, from the farthest region too. A 1 GiB POST
# from eu-north-1 to the us-west-1 bucket took 70 s (15 MB/s, 2026-11-08),
# and a store exports at about 40 MB/s at 2 threads to Parquet 0.7 its
# size: 512 MB takes about 13 s and 23 s, and an interruption that finds
# one uploading and another open still uploads both within its window.
ROTATE_MB = 512
# What farm.py puts beside the worker on a host: the store's
# (hack/simlab/store_host.py, stdlib and the DuckDB CLI) and the uploads'
# modules, all a host imports.
STORE_HOST = ROOT / "hack" / "simlab" / "store_host.py"
HOST_FILES = [HERE / "worker.py", HERE / "s3sign.py", STORE_HOST]
# The rows a job's expected wall averages, the latest: code and instance
# types change what a job takes.
RECENT_ROWS = 64
# Walls shorter than this time no CPU generation (speeds), and a
# generation's rows weigh against this many of no difference at all.
SPEED_MIN_WALL_S = 5
SPEED_PRIOR_ROWS = 100
# The commit that made 250 µs strims-sim's default step, from 1 ms: a
# commit that contains it steps 250 µs, one that doesn't 1 ms, unless the
# environment names STRIMS_SIM_TICK_US (step_us).
STEP_DEFAULT = "c22e1da96"
# What a row's wall is taken times when it ran the 1 ms step and its job
# runs 250 µs, and over when the other way round (step_factor), by its
# wall per simulated minute at speed_ref's speed (minute_wall): 250 µs over
# 1 ms walls of cells of each size at fd6d8a278, walls here per simulated
# minute (the scenarios' cells taken as the WAN cases' 75 s): 100- and
# 50-peer cells, 74 and 30 s, 1.31 and 1.28; a 31-node twin of 195 s
# (its runs' 180 s), 10.3 s, 1.27; window-model WAN cells, 3.1-3.6 s,
# 1.66-1.72; a 3-viewer browsers star, 0.57 s, 2.37. Between the points by
# log wall, held past the ends.
STEP_FACTORS = ((0.6, 2.4), (3.4, 1.7), (10.0, 1.3))
# The variables that set a job's simulated length, each with the seconds
# the run takes beside it (calibration_star's lead-in and tail, a sweep's
# 5 s start and 10 s tail); a job naming none is taken as a minute's.
SIM_SECS_KNOBS = {"STRIMS_SIM_CAL_SECS": 15, "STRIMS_SIM_STREAM_SECS": 15}
# A test and environment with this many rows of a job's own step is timed
# by those alone.
STEP_NEW_ROWS = 8
# When the 250 µs default landed: a row before it ran the old step, of
# whatever commit, and one after it of a commit git doesn't know is taken
# as the new step's (step_us); a test run that began later with an estimate
# that doesn't say how much of it rows of another step timed pooled them
# unscaled (past_ratios).
STEP_DEFAULT_AT = "2026-11-24T05:42:00+00:00"
# EC2 bills a minute at least, and an instance's public IPv4 address
# ($0.005/h) and 16 GiB gp3 root volume ($0.08/GiB-month) on top of its
# spot price.
MIN_BILLED_S = 60
INSTANCE_EXTRA_HOURLY = 0.005 + 16 * 0.08 / 730
# AWS bills nothing for a spot instance it interrupts in its first hour,
# but by the second for one the run terminates: an interrupted instance is
# left for AWS to reclaim (2 minutes after its notice), and terminated only
# if it's still running this long after.
RECLAIM_GRACE = 300
# An interrupted instance of test jobs drains until its notice's time,
# taking nothing, and the loop ticks this often while one drains; it keeps
# the running jobs expected to end this soon (worker.py's NOTICE_FINISH_S).
DRAIN_TICK = 5
NOTICE_FINISH_S = 20
# How an instance AWS reclaimed ends (a fault injection's ends as the
# user's, and is billed).
SPOT_TERMINATION = "Server.SpotInstanceTermination"
# Every test row's test, environment, wall, time, type and commit
# (index_walls), how far
# each matrix's index.jsonl has been read into it, and a line per finished
# run.
WALLS = FARM / "walls.jsonl"
WALLS_READ = FARM / "walls-read.json"
COSTS = FARM / "costs.jsonl"
# S3's prices for the farm's bucket (us-west-1, US West (N. California)),
# from AWS's public price list (pricing.us-east-1.amazonaws.com/offers/
# v1.0/aws/AmazonS3/current/us-west-1/index.json and .../AWSDataTransfer/
# current/index.json), read 2026-11-08:
# - per request: PUT, COPY, POST and LIST (Requests-Tier1), and GET, HEAD
#   and the rest (Requests-Tier2);
# - storage per GB-month (the first 50 TB), of which the data takes its
#   week (S3_KEPT_DAYS, the lifecycle rule);
# - data transfer per GB between regions: an instance's uploads to the
#   bucket from another region (billed to the sender) and its fetches of
#   the binaries from it, eu-north-1, us-west-2 and us-west-1 alike; free
#   within the bucket's region;
# - out of the bucket to the internet (pulls to this host): the first
#   10 TB a month, past AWS's free 100 GB, which is left out.
# Uploads from this host are free. A GB is 2^30 bytes, as AWS bills.
S3_TIER1 = 0.0055 / 1000
S3_TIER2 = 0.0044 / 10000
S3_STORAGE_GB_MONTH = 0.026
S3_KEPT_DAYS = 7
S3_INTER_REGION_GB = 0.02
S3_INTERNET_GB = 0.09
GB = 1 << 30
# The aws CLI's multipart threshold and part size (its defaults): it
# uploads a file past it a part a request, and two more to start and end.
CLI_PART = 8 * 1024 * 1024
# Every run's S3 use (S3Use), a line each: the controller's requests at
# each tick that made some, an instance's own (its POSTs, by its count)
# each time that count grows, as its running total, and each pull of the
# run's data to this host (hack/sim-db/simdb.py's).
S3_LEDGER = FARM / "s3.jsonl"
# Each test binary's sha256 by its name in bin/, with the size and mtime it
# was hashed at.
BIN_HASHES = FARM / "bin-hashes.json"
# A test matrix's index of its jobs' data, a line a job (store).
INDEX = "index.jsonl"
# A test matrix's journal of the index lines its jobs' flushes have yet to
# land (store), which a controller that dies hard leaves for the next run
# of the matrix (recover_pending): an instance it left flushes what it
# holds once idle.
PENDING = "pending.jsonl"
# How long a controller that stops early (an exception, a signal) waits
# for its instances to flush what they hold (wind_down): a notice's span.
WIND_DOWN_S = 120
# Each sim's knob naming the dir it writes its tables to (hack/sim-db).
OUT_KNOBS = {"strims-sim": "STRIMS_SIM_OUT"}
# A test matrix's sim, as fields.toml names it, by its package.
SIM_OF_PACKAGE = {"strims-sim": "strims-sim"}
# Every test index line's key, matrix, offset in its index.jsonl, job id
# and time, a line each (row_index), and how far each matrix's index.jsonl
# has been read into it.
ROW_KEYS = FARM / "index-keys.jsonl"
ROW_KEYS_READ = FARM / "index-keys-read.json"
# The seed knobs, which reports don't group by.
SEED_KEYS = {"STRIMS_SIM_SEED"}
# What a test binary is built from: commits that change none of it share
# a binary, and jobs.
SOURCES = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates", "third_party"]
# What a testbed arm's source always covers: run.sh and its images.
TESTBED = "hack/testbed"
# run.sh's parser of its link specs, which a testbed arm's bundle carries
# as LINK_BIN when its tree has it.
LINK_EXAMPLE = "crates/strims-wan/examples/testbed_link.rs"
LINK_BUILD = "cargo build --release --locked -p strims-wan --example testbed_link"
LINK_ARTIFACT = "$CARGO_TARGET_DIR/release/examples/testbed_link"
# How long a host whose store broke may drain (its worker ends it once its
# results are taken and its flushes are up, worker.BROKEN_GRACE_S at most)
# before it is terminated.
BROKEN_WAIT_S = worker.BROKEN_GRACE_S + 120
# run.sh's samplers (TCSAMPLE_BIN, SSSAMPLE_BIN), which it builds with gcc
# where they're not given and a host has none: built here, static, from
# the arm's tree when it has their sources, as artifacts.
SAMPLERS = {"TCSAMPLE_BIN": "tcsample", "SSSAMPLE_BIN": "sssample"}
# The artifacts build_testbed adds to a bundle when the arm's tree has their
# sources, by name and source: part of a bundle's name (Matrix.bin_name), so
# a farm.py that adds another set names its bundles apart and never takes
# one another packed without them.
ADDED_ARTIFACTS = [["LINK_BIN", LINK_EXAMPLE],
                   *([var, f"{TESTBED}/{name}.c"] for var, name in sorted(SAMPLERS.items()))]
# The keys only test matrices take.
TEST_KEYS = {"package", "target", "test", "slot_mem_gib", "canary", "derive"}
CAPACITY_ERRORS = {
    "InsufficientInstanceCapacity",
    "InsufficientCapacity",
    "SpotMaxPriceTooLow",
    "Unsupported",
}
QUOTA_ERRORS = {"MaxSpotInstanceCountExceeded", "VcpuLimitExceeded"}
# The account's API request rate in a region ran out: its launches wait
# THROTTLE_BACKOFF while the tick plans the deficit elsewhere.
THROTTLE_ERRORS = {"RequestLimitExceeded", "Throttling", "ThrottlingException"}
# Retries of an aws CLI call that fails transiently (aws_cli), a delay
# before each.
AWS_RETRIES = (2, 5, 15)
# The aws CLI's timeouts, in seconds: to connect, on every call (its
# default is 60), and to read an answer, on the EC2 and service-quotas
# calls (aws), whose answers are small and quick; S3's transfers keep the
# CLI's 60.
AWS_CONNECT_S = 10
AWS_READ_S = 20
# A transient failure: the CLI's own errors when no answer came (a connect
# or read timeout, a connection closed or reset, a TLS handshake cut off
# by an EOF or a reset, an endpoint it couldn't reach), and the codes of
# an answer that throttles or failed on the service's side (aws_transient).
# A certificate that fails to verify is no transient: it fails again.
AWS_NO_ANSWER = re.compile(
    r"(Connect|Read) timeout on endpoint URL|Could not connect to the endpoint URL"
    r"|Connection was closed before we received a valid response|Connection reset by peer"
    r"|SSL validation failed for \S+ .*(EOF|reset)"
)
AWS_TRANSIENT_CODES = THROTTLE_ERRORS | {
    "EC2ThrottledException", "RequestThrottled", "RequestThrottledException", "ThrottledException",
    "TooManyRequestsException", "SlowDown", "BandwidthLimitExceeded", "RequestTimeout",
    "RequestTimeoutException", "PriorRequestNotComplete", "InternalError", "InternalFailure",
    "ServiceUnavailable", "Unavailable", "ServiceException", "InternalServerException",
}


class Log:
    def __init__(self) -> None:
        self.files = []
        self.lock = threading.Lock()

    def open(self, path: Path) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        self.files.append(path.open("a"))

    def __call__(self, msg: str) -> None:
        line = f"[{time.strftime('%H:%M:%S')}] {msg}"
        with self.lock:
            try:
                print(line, flush=True)
            except OSError:
                pass  # the terminal is gone (SIGHUP); the files have it
            for f in self.files:
                f.write(line + "\n")
                f.flush()


log = Log()


def git(*args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout.strip()


# --- matrices -----------------------------------------------------------


@dataclasses.dataclass(frozen=True)
class Job:
    id: str
    arm: str
    commit: str
    source: str
    bin: str
    test: str
    env: tuple[tuple[str, str], ...]
    # What the id hashes, with the binary's sha256 and how the worker runs
    # it for the source: "" for a testbed job, or until the binary is built.
    key: str = ""
    # The id of the job whose row this one waits for, and the variables it
    # takes from that row (its [[derive]] table's `set`).
    after: str = ""
    derive: tuple[tuple[str, str], ...] = ()
    # A testbed job's (its bin is its arm's bundle): its repeat, the group
    # it goes to a host with, and the matrix's files as (variable, name in
    # bin/).
    kind: str = "test"
    repeat: int = 0
    group: str = ""
    files: tuple[tuple[str, str], ...] = ()


@dataclasses.dataclass
class Derive:
    """A [[derive]] table."""

    when: dict[str, set[str]]
    src: dict[str, str]
    set: tuple[tuple[str, str], ...]

    def matches(self, env: dict[str, str]) -> bool:
        return all(env.get(k) in vs for k, vs in self.when.items())


def round_half_away(x: float) -> int:
    """x to the nearest integer, halves away from zero, as Rust's
    f64::round does."""
    a = abs(x)
    r = math.floor(a)
    if a - r >= 0.5:
        r += 1
    return int(math.copysign(r, x))


def current_row(sim: str | None, row: dict) -> dict:
    """A row `sim` wrote (None: a testbed's, read as it is), its renamed
    fields under their current names (vocab.canonical_row), as the
    catalog's rows view reads it."""
    return row if sim is None else vocab.canonical_row(row, sim)


def derived_env(job: "Job", row: dict, sim: str | None = None) -> tuple[dict[str, str], str | None]:
    """The variables `job` takes from the row of the job it waits on (a
    row `sim` wrote), or why it can't; a field by its current name
    (vocab.resolve), the row's renamed fields under theirs (current_row)."""
    out = {}
    row = current_row(sim, row)
    for var, spec in job.derive:
        field, _, how = spec.partition(":")
        if sim is not None:
            field = vocab.resolve(field, sim)
        v = row.get(field)
        if how == "round":
            if isinstance(v, bool) or not isinstance(v, (int, float)):
                return {}, f"{var}: the row's {field} is {v!r}, not a number"
            v = round_half_away(v)
        elif isinstance(v, bool) or not isinstance(v, (int, float, str)):
            return {}, f"{var}: the row's {field} is {v!r}"
        out[var] = str(v)
    return out, None


def job_hash(head: object, package: str, target: str, test: str, env: tuple, derive: Derive | None) -> str:
    """A test job's id (head: its source) or key (head: its binary's sha256,
    the worker's arguments and environment for it): the hash of head, the
    package, target and test, the sorted environment and the [[derive]]
    table, if any."""
    key = [head, package, target, test, env]
    if derive is not None:
        key.append([sorted(derive.src.items()), derive.set])
    return hashlib.sha256(json.dumps(key).encode()).hexdigest()[:16]


@dataclasses.dataclass(frozen=True)
class Item:
    """A job as queued: the original or its verify copy, which the worker
    knows by another id."""

    job: Job
    copy: str = ""

    @property
    def wid(self) -> str:
        return self.job.id + self.copy


class Matrix:
    def __init__(self, path: str) -> None:
        self.path = Path(path)
        self.name = self.path.stem
        m = tomllib.loads(self.path.read_text())
        self.kind = m.get("kind", "test")
        self.env = {k: str(v) for k, v in m.get("env", {}).items()}
        self.axes = {k: [str(x) for x in v] for k, v in m.get("axes", {}).items()}
        # arm -> its git ref, and arm -> the settings it layers over [env]
        self.arms, self.arm_env = self.parse_arms(m["arms"])
        # The sim whose rows its jobs write, None for a testbed's.
        self.sim: str | None = None
        if self.kind == "testbed":
            self.parse_testbed(m)
            columns = []
        elif self.kind == "test":
            self.package = m["package"]
            self.sim = SIM_OF_PACKAGE.get(self.package, self.package)
            self.target = m["target"]
            test = m["test"]
            self.tests = [str(t) for t in test] if isinstance(test, list) else [str(test)]
            self.slot_mem_gib = float(m.get("slot_mem_gib", 2))
            self.canary = {k: str(v) for k, v in m.get("canary", {}).items()}
            self.derives = [self.parse_derive(i, d) for i, d in enumerate(m.get("derive", []))]
            columns = ["delivery:mean,min", "lag_p50_ms:median", "lag_p99_ms:median,max"]
        else:
            sys.exit(f'{self.path}: kind = {self.kind!r}: "test" (the default) or "testbed"')
        rep = m.get("report", {})
        self.columns = rep.get("columns", columns)
        self.group = rep.get(
            "group",
            ["arm"]
            + (["test"] if len(self.tests) > 1 else [])
            + [k for k in self.axes if k not in SEED_KEYS],
        )
        self.state = FARM / self.name
        self.commits: dict[str, str] = {}
        self.sources: dict[str, str] = {}

    def parse_arms(self, arms: dict) -> tuple[dict[str, str], dict[str, dict[str, str]]]:
        """[arms]' refs, and each arm's settings: none for an arm that is a
        git ref, its `env` for one that is a table {ref, env}. A test
        matrix's job of an arm takes [env], then the arm's settings, then
        its axes, so a setting may override [env] but no axis."""
        def bad(name: str, msg: str):
            sys.exit(f"{self.path}: [arms] {name}: {msg}")

        refs, envs = {}, {}
        for name, v in arms.items():
            if not isinstance(v, dict):
                refs[name], envs[name] = str(v), {}
                continue
            # A testbed's paired group hashes the environment its arms
            # share (testbed_jobs).
            if self.kind == "testbed":
                bad(name, "a testbed matrix's arm is a git ref alone: the arms of a paired group run one "
                          "environment, [env]'s and the axes'")
            extra = sorted(set(v) - {"ref", "env"})
            if extra:
                bad(name, f"an arm's table takes ref and env, not {', '.join(extra)}")
            if not isinstance(v.get("ref"), str):
                bad(name, "an arm's table needs ref, a git ref")
            env = v.get("env", {})
            if not isinstance(env, dict):
                bad(name, "env is a table, as [env] is")
            if set(env) & set(self.axes):
                bad(name, f"env sets {sorted(set(env) & set(self.axes))}, which [axes] set")
            # Its values read as [env]'s, so a line moved between them
            # keeps its value.
            refs[name], envs[name] = v["ref"], {k: str(x) for k, x in env.items()}
        return refs, envs

    def parse_testbed(self, m: dict) -> None:
        def bad(msg: str):
            sys.exit(f"{self.path}: {msg}")

        if TEST_KEYS & set(m):
            bad(f"a testbed matrix takes no {', '.join(sorted(TEST_KEYS & set(m)))}")
        if "report" in m:
            bad("a testbed matrix takes no [report]: its runs' results are the lake's (farm.py report names "
                "the farm runs that hold them)")
        self.tests, self.slot_mem_gib, self.canary, self.derives = [""], 0.0, {}, []
        self.repeats = int(m.get("repeats", 1))
        if self.repeats < 1:
            bad("repeats is at least 1")
        self.host_cores = int(m.get("host_cores", 4))
        self.host_mem_gib = float(m.get("host_mem_gib", 0))
        self.paired = bool(m.get("paired", True))
        # The suite cell its runs stand for, and the twin knobs their
        # tables take beside their settings' (testbed_tables' --knob).
        self.cell = str(m["cell"]) if "cell" in m else None
        self.knobs = {str(k): str(v) for k, v in m.get("knobs", {}).items()}
        # variable -> each repeat's value, the r-th repeat's r-th
        self.repeat_env = {str(k): [str(x) for x in v] for k, v in m.get("repeat_env", {}).items()}
        short = sorted(k for k, v in self.repeat_env.items() if len(v) < self.repeats)
        if short:
            bad(f"[repeat_env] {', '.join(short)}: fewer values than the {self.repeats} repeats")
        self.source_paths = sorted({*map(str, m.get("sources", SOURCES)), TESTBED})
        self.commands = [str(c) for c in m.get("build", {}).get("commands", [])]
        self.artifacts = {k: str(v) for k, v in m.get("artifacts", {}).items()}
        # variable -> its path, which may name the job's variables
        self.files = {k: str(v) for k, v in m.get("files", {}).items()}
        # name in bin/ -> the file here, for the jobs made so far
        self.shipped: dict[str, Path] = {}
        given = [set(self.env) | set(self.axes), set(self.artifacts), set(self.files), set(self.repeat_env)]
        twice = set().union(*(a & b for a, b in itertools.combinations(given, 2)))
        if twice:
            bad(f"{sorted(twice)} set twice ([env] or [axes], [artifacts], [files], [repeat_env])")

    def parse_derive(self, i: int, d: dict) -> Derive:
        def bad(msg: str):
            sys.exit(f"{self.path}: [[derive]] {i + 1}: {msg}")

        known = set(self.env) | set(self.axes) | {k for e in self.arm_env.values() for k in e}
        when = {
            k: {str(x) for x in (v if isinstance(v, list) else [v])}
            for k, v in d.get("when", {}).items()
        }
        src = {k: str(v) for k, v in d.get("from", {}).items()}
        sets = tuple(sorted((k, str(v)) for k, v in d.get("set", {}).items()))
        if not when or not src or not sets:
            bad("it needs when, from and set")
        if set(when) - known or set(src) - known:
            bad(f"when and from name {sorted((set(when) | set(src)) - known)}, not in [env], [axes] or an arm's env")
        if {k for k, _ in sets} & known:
            bad(f"set names {sorted({k for k, _ in sets} & known)}, which [env], [axes] or an arm's env set")
        for k, spec in sets:
            field, _, how = spec.partition(":")
            if not field or how not in ("", "round"):
                bad(f"set {k} = {spec!r}: a row field, or field:round")
        return Derive(when, src, sets)

    def row_fields(self) -> list[str]:
        """The fields of its rows the controller reads, which a test job's
        index line keeps: its [report] columns' and [[derive]] tables', each
        by every name a row may hold it under (vocab.aliases: an older
        binary's row its retired one)."""
        out = []
        for spec in self.columns:
            out += spec.partition(":")[0].split("/")
        for d in self.derives:
            out += [s.partition(":")[0] for _, s in d.set]
        return list(dict.fromkeys(n for f in out for n in vocab.aliases(f)))

    def derive_of(self, env: dict[str, str]) -> Derive | None:
        hits = [d for d in self.derives if d.matches(env)]
        if len(hits) > 1:
            sys.exit(f"{self.path}: a job matches two [[derive]] tables: {env}")
        return hits[0] if hits else None

    def resolve(self) -> None:
        paths = self.source_paths if self.kind == "testbed" else SOURCES
        for arm, ref in self.arms.items():
            commit = git("rev-parse", "--verify", f"{ref}^{{commit}}")
            tree = git("ls-tree", commit, *paths)
            self.commits[arm] = commit
            self.sources[arm] = hashlib.sha256(tree.encode()).hexdigest()[:12]

    def bin_name(self, source: str) -> str:
        if self.kind == "testbed":
            key = json.dumps([source, self.commands, sorted(self.artifacts.items()), ADDED_ARTIFACTS])
            return f"testbed-{hashlib.sha256(key.encode()).hexdigest()[:12]}.tar.gz"
        return f"{self.package}-{self.target}-{source}"

    def job(self, arm: str, test: str, env: dict[str, str], derive: Derive | None = None,
            after: str = "") -> Job:
        source = self.sources[arm]
        env_t = tuple(sorted(env.items()))
        bin_ = self.bin_name(source)
        h = bin_hash(bin_)
        return Job(
            job_hash(source, self.package, self.target, test, env_t, derive), arm, self.commits[arm],
            source, bin_, test, env_t,
            key=job_hash([h, worker.TEST_ARGS, worker.TEST_ENV], self.package, self.target, test, env_t, derive)
            if h else "",
            after=after, derive=derive.set if derive is not None else (),
        )

    def file_of(self, var: str, env: dict[str, str]) -> str:
        """[files]' `var` for a job of `env`: its name in bin/, which hashes
        the file."""
        p = (self.path.parent / expand(self.files[var], env)).resolve()
        if not p.is_file():
            sys.exit(f"{self.path}: [files] {var}: no file {p}")
        name = f"file-{hashlib.sha256(p.read_bytes()).hexdigest()[:12]}-{p.name}"
        self.shipped[name] = p
        return name

    def testbed_job(self, arm: str, env: dict[str, str], repeat: int, group: str) -> Job:
        # A trace link needs tracelink, which run.sh builds with gcc, and
        # its trace files on the host: neither reaches a farm host.
        for k in ("SEED_LINK", "VIEWER_LINK", "LINKS"):
            specs = env.get(k, "").split() if k == "LINKS" else [env.get(k, "")]
            specs = [s.split(":", 1)[-1] for s in specs]
            if any(s.split(",")[0] == "trace" for s in specs):
                sys.exit(f"{self.path}: {k}={env[k]}: a trace link runs on a local testbed alone")
        source = self.sources[arm]
        env_t = tuple(sorted(env.items()))
        files = tuple(sorted((k, self.file_of(k, env)) for k in self.files))
        key = ["testbed", source, self.commands, sorted(self.artifacts.items()), files, env_t, repeat]
        if self.cell is not None or self.knobs:
            key += [self.cell, sorted(self.knobs.items())]
        jid = hashlib.sha256(json.dumps(key).encode()).hexdigest()[:16]
        return Job(
            jid, arm, self.commits[arm], source, self.bin_name(source), "", env_t,
            kind="testbed", repeat=repeat, group=group or jid, files=files,
        )

    def testbed_jobs(self) -> list[Job]:
        """Group by group, repeat by repeat: each group's arms in turn, their
        order rotated a place per repeat and per environment, so each
        environment's arms take turns going first."""
        keys = list(self.axes)
        arms = list(self.arms)
        out = []
        for repeat in range(1, self.repeats + 1):
            for i, combo in enumerate(itertools.product(*(self.axes[k] for k in keys))):
                env = {**self.env, **dict(zip(keys, combo))}
                env.update({k: v[repeat - 1] for k, v in self.repeat_env.items()})
                group = ""
                if self.paired:
                    key = json.dumps([self.name, sorted(env.items()), repeat])
                    group = hashlib.sha256(key.encode()).hexdigest()[:12]
                k = (repeat - 1 + i) % len(arms)
                out += [self.testbed_job(a, env, repeat, group) for a in arms[k:] + arms[:k]]
        return out

    def jobs(self) -> list[Job]:
        """The axes' jobs, and the jobs derived ones wait on, then the
        derived jobs. A job's environment is [env], its arm's settings
        over that, and its axes' values over both. The job a derived one
        waits on differs from it only in variables its environment has."""
        if self.kind == "testbed":
            return self.testbed_jobs()
        keys = list(self.axes)
        plain, derived = [], []
        ids = set()
        for arm in self.arms:
            for test in self.tests:
                for combo in itertools.product(*(self.axes[k] for k in keys)):
                    env = {**self.env, **self.arm_env[arm], **dict(zip(keys, combo))}
                    d = self.derive_of(env)
                    if d is None:
                        plain.append(self.job(arm, test, env))
                        ids.add(plain[-1].id)
                        continue
                    if set(d.src) - set(env):
                        i = next(i for i, x in enumerate(self.derives) if x is d)
                        sys.exit(f"{self.path}: [[derive]] {i + 1}: from names {sorted(set(d.src) - set(env))}, "
                                 f"which arm {arm}'s jobs it selects don't have")
                    src_env = {**env, **d.src}
                    if src_env == env:
                        sys.exit(f"{self.path}: a [[derive]] job would wait on itself: {env}")
                    if self.derive_of(src_env) is not None:
                        sys.exit(f"{self.path}: a job waited on waits on another: {src_env}")
                    src = self.job(arm, test, src_env)
                    derived.append((src, self.job(arm, test, env, d, src.id)))
        out = list(plain)
        for src, _ in derived:
            if src.id not in ids:
                out.append(src)
                ids.add(src.id)
        return out + [j for _, j in derived]

    def canary_job(self) -> Job:
        first = next(j for j in self.jobs() if not j.after)
        return self.job(first.arm, first.test, {**dict(first.env), **self.canary})


def run_name(matrices: list[Matrix]) -> str:
    """The matrices' names, sorted and joined with "+": the run's tag, so a
    rerun of the same matrices adopts its instances. EC2 tag values take
    256 characters, and the Name tag is sim-farm-<run>: a longer name gives
    way to the first matrix's, the count of the others and a hash of all of
    them, and the run's state lists them (run_matrices)."""
    names = sorted(m.name for m in matrices)
    if len(set(names)) < len(names):
        sys.exit(f"two matrices share a name: {names}")
    if len(names) > 1 and any("+" in n for n in names):
        sys.exit(f"a matrix run with others can't have a + in its name: {names}")
    name = "+".join(names)
    if len(f"sim-farm-{name}") > 256:
        h = hashlib.sha1(name.encode()).hexdigest()[:8]
        name = f"{names[0]}+{len(names) - 1}more-{h}"
        if len(f"sim-farm-{name}") > 256:
            sys.exit(f"{names[0]}: the name is too long for EC2's 256-character tag limit")
    return name


def past_boot_s(kind: str) -> float:
    """The mean boot of the last few runs of this kind (costs.jsonl), else
    DEFAULT_BOOT_S."""
    got = [r["boot_s"] for r in read_jsonl(COSTS) if r.get("kind") == kind and r.get("boot_s")][-5:]
    return statistics.fmean(got) if got else DEFAULT_BOOT_S


def past_ratios(kind: str = "test") -> tuple[float, float, int]:
    """What the last few finished runs of `kind` took over their model's
    wall time and cost (costs.jsonl), the medians, and how many runs: what
    the model leaves out (the syncs' latency, the waves of jobs, the end).
    A run that stored no row, or rows of under half the jobs its estimate
    counted, is left out: its jobs failed, as they do at once on a broken
    image or binary, so its wall and cost are its boots' and failures', not
    its work's. A test run whose model rows of another
    step timed for the most part (old_step_share over a half; unsaid, any
    run since STEP_DEFAULT_AT, which took them unscaled) is left out: its
    ratio is step_factor's error, which the scaled rows of later runs would
    count again. A testbed run's ratio is over its hosts' model
    (`host_wall_s`, `host_cost`: testbed_estimate's before the downlink
    bound), and a run whose model's wall the downlink bound set is left
    out: its wall is the downlink's, which the bound counts."""
    def step_clean(r: dict) -> bool:
        share = r["estimate"].get("old_step_share")
        if share is None:
            return kind != "test" or r.get("began", r.get("at", "")) < STEP_DEFAULT_AT
        return share <= 0.5

    past = [
        r for r in read_jsonl(COSTS)
        if r.get("kind") == kind and not r.get("interrupted") and r.get("jobs")
        and r["jobs"] >= (r.get("estimate") or {}).get("jobs", 0) / 2
        and r.get("wall_s") and r.get("cost")
        and (r.get("estimate") or {}).get("model_wall_s", (r.get("estimate") or {}).get("wall_s"))
        and step_clean(r) and "model" not in r["estimate"].get("downlink_set", ())
    ][-5:]
    if not past:
        return 1.0, 1.0, 0
    model = [(r["estimate"].get("host_wall_s", r["estimate"].get("model_wall_s", r["estimate"]["wall_s"])),
              r["estimate"].get("host_cost", r["estimate"].get("model_cost", r["estimate"]["cost"])))
             for r in past]
    return (
        statistics.median(r["wall_s"] / w for r, (w, _) in zip(past, model)),
        statistics.median(r["cost"] / c for r, (_, c) in zip(past, model)),
        len(past),
    )


def active_s(spans: list[tuple[float, float, int]]) -> float:
    """The seconds at least one of the transfers `spans` (start, end,
    bytes) was under way: their union's length."""
    total, until = 0.0, -math.inf
    for a, b, _ in sorted(spans):
        if b > until:
            total += b - max(a, until)
            until = b
    return total


def past_downlink() -> tuple[float, int]:
    """This host's downlink in bytes a second, the median of the last few
    testbed runs' (costs.jsonl: the bytes they fetched over the seconds a
    fetch was under way), and how many runs; DOWNLINK_BYTES_S and 0 while
    none recorded any."""
    rates = [r["fetch_bytes"] / r["fetch_active_s"] for r in read_jsonl(COSTS)
             if r.get("kind") == "testbed" and r.get("fetch_bytes") and r.get("fetch_active_s")][-5:]
    return (statistics.median(rates), len(rates)) if rates else (DOWNLINK_BYTES_S, 0)


def viewer_s(env: dict[str, str]) -> int:
    """A testbed job's viewer-seconds: VIEWERS times SECS, run.sh's
    defaults (3, 180) where unset."""
    return int(env.get("VIEWERS", "3")) * int(env.get("SECS", "180"))


def fetched_rows() -> list[dict]:
    """Every testbed row that recorded its fetch's bytes, in any matrix's
    rows.jsonl, each run once (a run of several matrices is in each)."""
    seen: dict[tuple, dict] = {}
    for path in sorted(FARM.glob("*/rows.jsonl")):
        for r in read_jsonl(path):
            if r.get("kind") == "testbed" and r.get("fetch_bytes"):
                seen.setdefault((r.get("id"), r.get("host")), r)
    return list(seen.values())


def past_stored_per_job(kind: str = "test") -> float:
    """The bytes of tables a job of a run of `kind` put in S3, the median
    over the last few finished runs that tell (costs.jsonl's s3 over their
    jobs)."""
    per = [
        r["s3"]["stored"] / r["jobs"] for r in read_jsonl(COSTS)
        if r.get("kind") == kind and not r.get("interrupted") and r.get("jobs")
        and (r.get("s3") or {}).get("stored")
    ][-5:]
    return statistics.median(per) if per else 0.0


def run_matrices(run: str) -> list[str]:
    """The matrices of a run, as its state lists them."""
    if not run or "/" in run or run.startswith("."):
        return []
    try:
        return (FARM / run / "matrices").read_text().split()
    except OSError:
        return []


def read_jsonl(path: Path, unique: bool = False) -> list[dict]:
    """A JSON-lines file's records; a last line without its newline is one
    another process is still appending, and is left for the next read, and
    a line that doesn't parse (a torn append's, append_jsonl) is skipped.
    With `unique`, a line that repeats an earlier one is skipped too."""
    if not path.exists():
        return []
    text = path.read_text()
    lines = text[: text.rfind("\n") + 1].splitlines()
    out = []
    for line in dict.fromkeys(lines) if unique else lines:
        if line.strip():
            try:
                out.append(json.loads(line))
            except ValueError:
                continue
    return out


def append_jsonl(path: Path, recs: list[dict]) -> None:
    """Appends the records in one write, holding an exclusive flock on the
    file: runs at once share walls.jsonl and costs.jsonl. A file that
    doesn't end in a newline ends in a torn append (a writer that died or
    ran out of disk; the lock rules out one in progress): the records start
    a line after it, so it stays a line of its own, which readers skip."""
    if not recs:
        return
    with path.open("ab+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        torn = False
        if end := f.seek(0, os.SEEK_END):
            f.seek(end - 1)
            torn = f.read(1) != b"\n"
        f.write((("\n" if torn else "") + "".join(json.dumps(r) + "\n" for r in recs)).encode())
        f.flush()
        os.fsync(f.fileno())


# --- job times ----------------------------------------------------------


def row_head(line: bytes) -> dict | None:
    """An index.jsonl or rows.jsonl line's fields but its `row`, which
    comes last and can be large."""
    i = line.find(b', "row": ')
    for text in ([line[:i] + b"}"] if i > 0 else []) + [line]:
        try:
            return json.loads(text)
        except ValueError:
            pass
    return None


def index_walls() -> list[dict]:
    """Every test row's test, environment, wall, time, instance type and
    commit here, a row copied from another matrix aside: walls.jsonl,
    after it takes in what each matrix's index.jsonl has added since it was
    last read (all of it the first time). A pass cut off before it saved how
    far it read takes the same rows in again, as the same lines: a line
    counts once."""
    FARM.mkdir(parents=True, exist_ok=True)
    with (FARM / "walls.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            read = json.loads(WALLS_READ.read_text())
        except (OSError, ValueError):
            read = {}
        new = []
        for path in sorted(FARM.glob(f"*/{INDEX}")):
            key = f"{path.parent.name}/{INDEX}"
            at = read.get(key, 0)
            if at > path.stat().st_size:
                at = 0  # rewritten
            with path.open("rb") as f:
                f.seek(at)
                for line in f:
                    if not line.endswith(b"\n"):
                        break  # still being written
                    at += len(line)
                    rec = row_head(line)
                    if rec and rec.get("kind", "test") == "test" and rec.get("wall_s") and not rec.get("from"):
                        new.append({
                            "test": rec.get("test"), "env": rec.get("env", {}),
                            "wall_s": rec["wall_s"], "at": rec.get("at", ""),
                            "type": rec.get("type"), "commit": rec.get("commit"),
                        })
            read[key] = at
        append_jsonl(WALLS, new)
        tmp = WALLS_READ.with_suffix(".tmp")
        tmp.write_text(json.dumps(read))
        os.replace(tmp, WALLS_READ)
        return read_jsonl(WALLS, unique=True)


# --- rows across runs ---------------------------------------------------


def at_epoch(at: str | None) -> float:
    """An index line's `at`, as seconds since the epoch (0 without one)."""
    try:
        return datetime.datetime.fromisoformat(at).timestamp() if at else 0.0
    except ValueError:
        return 0.0


def row_index(mine: set[str], own: bool = False
              ) -> tuple[dict[str, tuple[str, int, str, float]], dict[str, collections.Counter]]:
    """The index of lines by key, index-keys.jsonl, after it takes in what
    each matrix's index.jsonl has added since it was last read (all of it
    the first time): each key's newest line, as its matrix, offset, job id
    and time (with `own`, of the matrices `mine` alone: --fresh), and for
    the matrices `mine` how many lines of each job they have, by (key, job
    id): jobs of other ids can share a key."""
    FARM.mkdir(parents=True, exist_ok=True)
    with (FARM / "index-keys.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            state = json.loads(ROW_KEYS_READ.read_text())
        except (OSError, ValueError):
            state = {}
        read = state.setdefault("read", {})
        new = []
        for path in sorted(FARM.glob(f"*/{INDEX}")):
            name = path.parent.name
            at = read.get(name, 0)
            size = path.stat().st_size
            if at > size:
                at = 0  # rewritten
            if at == size:
                continue
            with path.open("rb") as f:
                f.seek(at)
                for line in f:
                    if not line.endswith(b"\n"):
                        break  # still being written
                    off = at
                    at += len(line)
                    rec = row_head(line)
                    if rec and rec.get("id") and rec.get("key"):
                        new.append([rec["key"], name, off, rec["id"], at_epoch(rec.get("at"))])
            read[name] = at
        append_jsonl(ROW_KEYS, new)
        tmp = ROW_KEYS_READ.with_suffix(".tmp")
        tmp.write_text(json.dumps(state))
        os.replace(tmp, ROW_KEYS_READ)
        # A pass cut off before it saved how far it read leaves its lines to
        # be indexed again: a line counts once, by where it is.
        newest: dict[str, tuple[str, int, str, float]] = {}
        have = {m: collections.Counter() for m in mine}
        seen = set()
        for key, name, off, jid, t in read_jsonl(ROW_KEYS):
            if (key not in newest or t >= newest[key][3]) and (not own or name in mine):
                newest[key] = (name, off, jid, t)
            if name in have and (name, off) not in seen:
                seen.add((name, off))
                have[name][(key, jid)] += 1
        return newest, have


def bad_keys() -> set[str]:
    """The keys of the jobs in any matrix's mismatches.jsonl, whose rows
    aren't a function of their binary and job."""
    return {
        rec["key"] for path in FARM.glob("*/mismatches.jsonl") for m in read_jsonl(path)
        for rec in (m["first"], m["again"]) if rec.get("key")
    }


def rows_at(places: list[tuple[str, int, str]]) -> list[dict | None]:
    """The index lines at (matrix, offset, job id) in the matrices'
    index.jsonl, in order; None where the line there isn't that job's."""
    out: list[dict | None] = [None] * len(places)
    order = sorted(range(len(places)), key=lambda i: places[i][:2])
    for name, idx in itertools.groupby(order, key=lambda i: places[i][0]):
        try:
            f = (FARM / name / INDEX).open("rb")
        except OSError:
            continue
        with f:
            for i in idx:
                f.seek(places[i][1])
                try:
                    rec = json.loads(f.readline())
                except ValueError:
                    continue
                if isinstance(rec, dict) and rec.get("id") == places[i][2]:
                    out[i] = rec
    return out


# What an estimate's `taken` tells of the line a job's row is taken from.
TAKEN_FIELDS = ("id", "arm", "commit", "key", "src", "at", "from")


def copy_row(rec: dict, job: Job, src: str) -> dict:
    """An index line as the copy of `job`'s matrix: its own id, arm,
    commit, test, binary and key, not a verify copy's, and `from` the
    matrix of the job that ran; its data is the one it points at. `row`
    goes last."""
    head = {k: v for k, v in rec.items() if k != "row"}
    return {
        **head, "id": job.id, "arm": job.arm, "commit": job.commit, "test": job.test, "copy": "",
        "binary": bin_hash(job.bin), "key": job.key, "from": rec.get("from") or src, "row": rec["row"],
    }


def env_key(env: dict[str, str], drop: set[str]) -> tuple:
    return tuple(sorted((k, v) for k, v in env.items() if k not in drop))


def gen_of(itype: str) -> str:
    """An instance type's CPU generation: its family but the letter (c7a,
    m7a and r7a run one CPU)."""
    return itype.split(".")[0][1:]


def speeds(recs: list[dict]) -> tuple[str | None, dict[str, float]]:
    """The CPU generation with the most rows, and each generation's work
    per slot against it: from the rows of the configs (commit, test, and
    environment but seeds) that ran on several generations, a fit of log
    wall as the config's term plus the generation's, over walls of
    SPEED_MIN_WALL_S or more; a generation of few rows is pulled toward 1
    (SPEED_PRIOR_ROWS)."""
    groups = collections.defaultdict(list)
    for r in recs:
        if r.get("type") and r["wall_s"] >= SPEED_MIN_WALL_S:
            key = (r.get("commit"), r["test"], env_key(r["env"], SEED_KEYS))
            groups[key].append((gen_of(r["type"]), math.log(r["wall_s"])))
    rows = [(k, g, lw) for k, v in groups.items() if len({g for g, _ in v}) > 1 for g, lw in v]
    if not rows:
        return None, {}
    gen: dict[str, float] = collections.defaultdict(float)
    for _ in range(30):
        sums = collections.defaultdict(lambda: [0.0, 0])
        for k, g, lw in rows:
            sums[k][0] += lw - gen[g]
            sums[k][1] += 1
        cfg = {k: t / n for k, (t, n) in sums.items()}
        sums = collections.defaultdict(lambda: [0.0, 0])
        for k, g, lw in rows:
            sums[g][0] += lw - cfg[k]
            sums[g][1] += 1
        gen = collections.defaultdict(float, {g: t / n for g, (t, n) in sums.items()})
    n = collections.Counter(g for _, g, _ in rows)
    ref = n.most_common(1)[0][0]
    return ref, {g: math.exp((gen[ref] - gen[g]) * n[g] / (n[g] + SPEED_PRIOR_ROWS)) for g in n}


_contains_default: dict[str, bool | None] = {}


def has_default_step(commit: str | None) -> bool | None:
    """Whether a commit contains STEP_DEFAULT (`git merge-base --is-ancestor
    STEP_DEFAULT C`), so steps 250 µs by default, cached per commit; None
    where git doesn't know it or there is none."""
    if not commit:
        return None
    if commit not in _contains_default:
        try:
            p = subprocess.run(["git", "merge-base", "--is-ancestor", STEP_DEFAULT, commit],
                               cwd=ROOT, capture_output=True, timeout=30)
            _contains_default[commit] = {0: True, 1: False}.get(p.returncode)
        except (OSError, subprocess.SubprocessError):
            _contains_default[commit] = None
    return _contains_default[commit]


def step_us(env: dict, commit: str | None, at: str | None = None) -> int | None:
    """The step a row (with its time `at`) or a job (none) runs, in µs: its
    STRIMS_SIM_TICK_US (None if that isn't a number), else 1000 for a row
    before STEP_DEFAULT_AT, else by whether its commit contains STEP_DEFAULT
    (has_default_step), else, where git doesn't know it, 250 for a job or a
    row since STEP_DEFAULT_AT."""
    if "STRIMS_SIM_TICK_US" in env:
        try:
            return int(env["STRIMS_SIM_TICK_US"])
        except ValueError:
            return None
    if at is not None and at < STEP_DEFAULT_AT:
        return 1000
    has = has_default_step(commit)
    return 1000 if has is False else 250


def minute_wall(wall_s: float, env: dict) -> float:
    """A wall per simulated minute: over the length its SIM_SECS_KNOBS
    variable sets, else the wall itself (a minute's)."""
    for k, extra in SIM_SECS_KNOBS.items():
        try:
            return wall_s * 60 / (float(env[k]) + extra)
        except (KeyError, ValueError, ZeroDivisionError):
            pass
    return wall_s


def step_factor(minute_s: float) -> float:
    """What a job whose 1 ms row took `minute_s` a simulated minute takes at
    the 250 µs step over that: STEP_FACTORS's, by log wall between its
    points and held past its ends. The step's cost is four times as much at
    250 µs, and the less else a simulated second costs, the more of its
    wall it is."""
    (w0, f0), *rest = STEP_FACTORS
    if minute_s <= w0:
        return f0
    for w1, f1 in rest:
        if minute_s <= w1:
            return f0 + (f1 - f0) * math.log(minute_s / w0) / math.log(w1 / w0)
        w0, f0 = w1, f1
    return f0


def at_step(rows: list[tuple[str, float, float, int | None]], step: int) -> list[tuple[str, float, bool]]:
    """Rows of (time, wall, wall a simulated minute, step) as (time, wall,
    scaled) at a job's `step`: a row of that step as it is, a 1 ms row for a
    250 µs job times step_factor's, a 250 µs row for a 1 ms job over it,
    and a row of any other step left out. With STEP_NEW_ROWS rows of the
    job's step, those alone."""
    out = []
    for at, w, per_min, s in rows:
        if s == step:
            out.append((at, w, False))
        elif {s, step} == {1000, 250}:
            f = step_factor(per_min)
            out.append((at, w * f if step == 250 else w / f, True))
    own = [r for r in out if not r[2]]
    return own if len(own) >= STEP_NEW_ROWS else out


def recent_mean(walls: list[tuple[str, float, bool]]) -> tuple[float, float]:
    """The mean wall of the latest RECENT_ROWS of (time, wall, scaled), and
    the share of those that were scaled."""
    got = sorted(walls)[-RECENT_ROWS:]
    return statistics.fmean(w for _, w, _ in got), sum(o for *_, o in got) / len(got)


def priors(owners: dict[str, list[tuple["Matrix", "Job"]]], recs: list[dict],
           speed: dict[str, float]) -> tuple[dict[str, float], dict[str, float]]:
    """Each job's expected wall at the speed of the generation with the
    most rows (speeds), from past rows (index_walls), if any: the
    mean of the latest RECENT_ROWS rows of its test and environment, seeds
    aside, else of its matrix's cell, the rows of its test whose environment
    is the matrix's [env] under its arm's settings but for the axes and what
    [[derive]] sets (another value of an axis), else whose environment has
    that among other variables (a knob the matrix doesn't name), as the same
    job of a matrix with those settings in [env] is; and the share of
    those rows scaled from another step. A row of the job's step (step_us)
    counts as it is, one of 1 ms or 250 µs when the job runs the other
    scaled by step_factor's, one of any other step not at all, and the rows
    of an environment with STEP_NEW_ROWS of the job's step those alone
    (at_step): a 1 ms row would time a 250 µs job short, by up to 1/2.4."""
    def wall(r: dict) -> tuple[str, float, float, int | None]:
        w = r["wall_s"] * speed.get(gen_of(r.get("type") or ""), 1.0)
        return r.get("at", ""), w, minute_wall(w, r["env"]), step_us(r["env"], r.get("commit"), r.get("at", ""))

    def job_step(j) -> int | None:
        return step_us(dict(j.env), getattr(j, "commit", None))

    exact = collections.defaultdict(list)
    for r in recs:
        exact[(r["test"], env_key(r["env"], SEED_KEYS))].append(wall(r))
    out, old_share = {}, {}
    missed = collections.defaultdict(list)
    for jid, own in owners.items():
        m, j = own[0]
        walls = at_step(exact.get((j.test, env_key(dict(j.env), SEED_KEYS)), []), job_step(j))
        if walls:
            out[jid], old_share[jid] = recent_mean(walls)
        else:
            missed[(m, tuple(sorted(m.arm_env[j.arm].items())))].append(j)
    for (m, layer), jobs in missed.items():
        drop = SEED_KEYS | set(m.axes) | {k for d in m.derives for k, _ in d.set}
        fixed = {k: v for k, v in {**m.env, **dict(layer)}.items() if k not in drop}
        cell, loose = collections.defaultdict(dict), collections.defaultdict(dict)
        for key, rows in exact.items():
            test, e = key[0], dict(key[1])
            if test in m.tests and all(e.get(k) == v for k, v in fixed.items()):
                loose[test][key] = rows
                if all(k in fixed or k in drop for k in e):
                    cell[test][key] = rows
        for j in jobs:
            envs = cell[j.test] or loose[j.test]
            walls = [w for rows in envs.values() for w in at_step(rows, job_step(j))]
            if walls:
                out[j.id], old_share[j.id] = recent_mean(walls)
    return out, old_share


# --- build --------------------------------------------------------------


_bin_hashes: dict[str, str] = {}


def bin_hash(name: str) -> str | None:
    """bin/<name>'s sha256, None if there's no such file: from
    bin-hashes.json while the file's size and mtime are those it was hashed
    at, else hashed and kept there."""
    if name in _bin_hashes:
        return _bin_hashes[name]
    try:
        f = (BIN / name).open("rb")
    except OSError:
        return None
    with f:
        st = os.fstat(f.fileno())
        try:
            saved = json.loads(BIN_HASHES.read_text())
        except (OSError, ValueError):
            saved = {}
        got = saved.get(name)
        if got and got["size"] == st.st_size and got["mtime_ns"] == st.st_mtime_ns:
            _bin_hashes[name] = got["sha256"]
            return got["sha256"]
        h = hashlib.file_digest(f, "sha256").hexdigest()
    with (FARM / "bin-hashes.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            saved = json.loads(BIN_HASHES.read_text())
        except (OSError, ValueError):
            saved = {}
        saved[name] = {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "sha256": h}
        tmp = BIN_HASHES.with_suffix(".tmp")
        tmp.write_text(json.dumps(saved, indent=0, sort_keys=True))
        os.replace(tmp, BIN_HASHES)
    _bin_hashes[name] = h
    return h


@contextlib.contextmanager
def checkout(commit: str):
    """A worktree of the commit under target/sim-farm/src, for as long as
    the block runs."""
    src = FARM / "src" / commit[:12]
    if src.exists():
        subprocess.run(["git", "worktree", "remove", "--force", str(src)], cwd=ROOT)
        shutil.rmtree(src, ignore_errors=True)
        git("worktree", "prune")
    git("worktree", "add", "--detach", str(src), commit)
    try:
        yield src
    finally:
        subprocess.run(["git", "worktree", "remove", "--force", str(src)], cwd=ROOT)


@contextlib.contextmanager
def building(out: Path, arm: str, commit: str):
    """The arm's checkout for its build into CARGO, holding BUILD_LOCK
    from before the checkout until the block ends; None if `out` is there
    once the lock is. A checkout made under the lock is newer than
    everything built in CARGO before it, so cargo builds every workspace
    crate from it (the module docs)."""
    with BUILD_LOCK.open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            log(f"waiting for another farm build ({BUILD_LOCK.relative_to(MAIN)})")
            fcntl.flock(lock, fcntl.LOCK_EX)
        if out.exists():
            yield None
            return
        log(f"building {arm} at {commit[:12]}")
        with checkout(commit) as src:
            yield src


def build(matrix: Matrix) -> None:
    matrix.resolve()
    BIN.mkdir(parents=True, exist_ok=True)
    if matrix.kind == "testbed":
        build_testbed(matrix)
        return
    for arm, commit in matrix.commits.items():
        out = BIN / matrix.bin_name(matrix.sources[arm])
        if out.exists():
            continue
        with building(out, arm, commit) as src:
            if src is None:
                continue
            env = {**os.environ, "CARGO_TARGET_DIR": str(CARGO), "CARGO_INCREMENTAL": "0"}
            cmd = [
                "cargo", "test", "--release", "--locked", "-p", matrix.package,
                "--test", matrix.target, "--no-run", "--message-format=json",
            ]
            p = subprocess.run(cmd, cwd=src, env=env, stdout=subprocess.PIPE, text=True)
            exe = None
            for line in p.stdout.splitlines():
                try:
                    m = json.loads(line)
                except json.JSONDecodeError:
                    continue
                t = m.get("target", {})
                if (
                    m.get("reason") == "compiler-artifact"
                    and m.get("executable")
                    and t.get("name") == matrix.target
                    and t.get("kind") == ["test"]
                ):
                    exe = m["executable"]
            if p.returncode or not exe:
                sys.exit(f"building {arm} ({commit[:12]}) failed")
            tmp = out.with_name(out.name + ".tmp")
            shutil.copy2(exe, tmp)
            os.replace(tmp, out)
            bin_hash(out.name)


def expand(spec: str, env: dict[str, str]) -> str:
    """$VAR and ${VAR} in a path, from `env`."""
    def var(m: re.Match) -> str:
        name = m.group(1) or m.group(2)
        if name not in env:
            sys.exit(f"{spec!r}: ${name} isn't set")
        return env[name]

    return re.sub(r"\$(?:\{(\w+)\}|(\w+))", var, spec)


def build_testbed(matrix: Matrix) -> None:
    matrix.jobs()  # each job's files
    for name, path in matrix.shipped.items():
        out = BIN / name
        if not out.exists():
            tmp = out.with_name(out.name + ".tmp")
            shutil.copy2(path, tmp)
            os.replace(tmp, out)
    for arm, commit in matrix.commits.items():
        out = BIN / matrix.bin_name(matrix.sources[arm])
        if out.exists():
            continue
        with building(out, arm, commit) as src:
            if src is None:
                continue
            env = {
                **os.environ, "CARGO_TARGET_DIR": str(CARGO), "CARGO_INCREMENTAL": "0",
                "STRIMS_ROOT": str(ROOT),
            }
            commands = list(matrix.commands)
            artifacts = dict(matrix.artifacts)
            # run.sh parses its link specs with its own tree's parser, which
            # a host can't build.
            if (src / LINK_EXAMPLE).is_file() and "LINK_BIN" not in artifacts:
                commands.append(LINK_BUILD)
                artifacts["LINK_BIN"] = LINK_ARTIFACT
            for var, name in SAMPLERS.items():
                if (src / TESTBED / f"{name}.c").is_file() and var not in artifacts:
                    commands.append(f'mkdir -p "$CARGO_TARGET_DIR/testbed" && gcc -O2 -static -o '
                                    f'"$CARGO_TARGET_DIR/testbed/{name}" {TESTBED}/{name}.c')
                    artifacts[var] = f"$CARGO_TARGET_DIR/testbed/{name}"
            for cmd in commands:
                if subprocess.run(["bash", "-c", cmd], cwd=src, env=env).returncode:
                    sys.exit(f"building {arm} ({commit[:12]}): `{cmd}` failed")
            if not (src / TESTBED).is_dir():
                sys.exit(f"{arm} ({commit[:12]}) has no {TESTBED}")
            paths = {var: src / expand(spec, env) for var, spec in sorted(artifacts.items())}
            for var, path in paths.items():
                if not path.exists():
                    sys.exit(f"building {arm} ({commit[:12]}): no artifact {var} at {path}")
            # Each artifact's stamp beside it, from the arm's own stamp.py.
            stamp = src / TESTBED / "stamp.py"
            stamped = stamp.is_file() and bool(paths)
            if stamped and subprocess.run(
                ["python3", str(stamp), "write", *map(str, paths.values())], cwd=src, env=env,
            ).returncode:
                sys.exit(f"building {arm} ({commit[:12]}): {TESTBED}/stamp.py write failed")
            tmp = out.with_name(out.name + ".tmp")
            with tarfile.open(tmp, "w:gz", dereference=True) as tar:
                tar.add(src / TESTBED, arcname=TESTBED)
                for var, path in paths.items():
                    tar.add(path, arcname=f"artifacts/{var}")
                    if stamped:
                        tar.add(f"{os.path.normpath(path)}.stamp", arcname=f"artifacts/{var}.stamp")
            os.replace(tmp, out)
        log(f"packed {arm} as {out.name} ({out.stat().st_size / 1e6:.1f} MB)")


# --- AWS ----------------------------------------------------------------


class AwsError(Exception):
    """A failed aws CLI call (aws): its answer's code, none without an
    answer, and whether any of its tries went unanswered, which may have
    gone through all the same. A failed launch that may have launched
    sets `token`, its client token (launch)."""

    def __init__(self, code: str, msg: str, unanswered: bool = False) -> None:
        super().__init__(msg)
        self.code = code
        self.unanswered = unanswered
        self.token: str | None = None


def aws_code(stderr: str) -> str:
    """The error code of a failed aws CLI call's answer; none without one."""
    m = re.search(r"An error occurred \(([^)]+)\)", stderr)
    return m.group(1) if m else ""


def aws_transient(stderr: str) -> bool:
    """Whether a failed aws CLI call may go through on another try: no
    answer came (AWS_NO_ANSWER), or the answer throttled or failed on the
    service's side, by one of AWS_TRANSIENT_CODES (InternalError,
    ServiceUnavailable, ...) or, where its body named no code, its bare
    5xx status (S3's HEAD). A 5xx with any other code is final, as EC2's
    capacity codes are. Any other answer is final, a 4xx above all: an
    auth or permission error (AccessDenied, UnauthorizedOperation) wants
    the farm user's policy changed, so it fails at once, and a request
    that's wrong fails again; so are the capacity and quota codes, which
    Run.scale answers by planning elsewhere."""
    code = aws_code(stderr)
    if code:
        return code in AWS_TRANSIENT_CODES or re.fullmatch(r"5\d\d", code) is not None
    return AWS_NO_ANSWER.search(stderr) is not None


def aws_cli(argv: list[str], final: Collection[str] = (), failed: list[str] | None = None,
            retry: bool = True) -> subprocess.CompletedProcess:
    """An aws CLI command: every call farm.py makes to AWS goes through it.
    It runs in a session of its own, so a ^C at the terminal reaches the
    controller alone, which lets a launch finish (Run.held) and terminates
    the run's instances before it exits. The CLI, in its standard retry
    mode, retries every transient class itself (no answer, a throttle, a
    500, 502, 503 or 504, a timeout code), making 5 attempts
    (AWS_MAX_ATTEMPTS), not its default 3, so a busy account's
    terminations and describes go through; the S3 calls make 5 too. It
    connects within AWS_CONNECT_S, not the CLI's 60 s.

    A transient failure (aws_transient) the CLI's attempts leave is tried
    again after each delay of AWS_RETRIES, unless its code is one of
    `final` or `retry` is false: one connect timeout to an endpoint failed a launch, and so a
    run's boots. Every call farm.py makes can be: run-instances carries a
    --client-token, the same on each try, so EC2 launches it once; the
    describes and terminations are idempotent, as are the S3 puts of
    content-addressed keys; and an import-key-pair, create-security-group
    or authorize-security-group-ingress tried again after the first went
    through unanswered finds it made (ensure_key, ensure_sg). `failed`,
    given, collects each failed try's stderr.

    Each try is a whole CLI invocation, so a call that gets no answer
    holds its caller (a tick; a launch, and with it Run.held's ^C and
    stop) through 4 tries of 5 attempts, the CLI's backoff between
    attempts (up to 1, 2, 4 and 8 s) and AWS_RETRIES' 22 s between tries:
    about 5 minutes at most where the endpoint can't be reached (connect
    timeouts of AWS_CONNECT_S), about 8 where it connects but never
    answers an EC2 call (AWS_READ_S), and longer for an S3 transfer,
    which reads for 60 s. A launch whose tries went unanswered then makes
    one try of its client token's describe (launch), which holds it about
    1 or 2 minutes more: about 6 minutes in all where EC2 can't be
    reached, about 10 where it never answers."""
    argv = [*argv, "--cli-connect-timeout", str(AWS_CONNECT_S)]
    env = {**os.environ, "AWS_MAX_ATTEMPTS": os.environ.get("AWS_MAX_ATTEMPTS", "5")}

    def once() -> subprocess.CompletedProcess:
        p = subprocess.run(argv, capture_output=True, text=True, start_new_session=True, env=env)
        if p.returncode and failed is not None:
            failed.append(p.stderr)
        return p

    retries = AWS_RETRIES if retry else ()
    for n, delay in enumerate(retries, 2):
        p = once()
        if not p.returncode or not aws_transient(p.stderr) or aws_code(p.stderr) in final:
            return p
        why = (p.stderr.strip().splitlines() or ["?"])[-1][-200:]
        log(f"aws {' '.join(argv[1:3])}: {why}; try {n} of {len(retries) + 1} in {delay} s")
        time.sleep(delay)
    return once()


def aws(region: str, *args: str, final: Collection[str] = (), retry: bool = True) -> dict:
    """An aws CLI call in `region` (aws_cli, `final` its codes that fail
    at once, `retry` false for one try), its JSON answer. It reads an
    answer within AWS_READ_S."""
    failed: list[str] = []
    p = aws_cli(["aws", *args, "--region", region, "--output", "json", "--cli-read-timeout", str(AWS_READ_S)],
                final, failed, retry)
    if p.returncode:
        raise AwsError(aws_code(p.stderr), p.stderr.strip(),
                       unanswered=any(AWS_NO_ANSWER.search(e) for e in failed))
    return json.loads(p.stdout) if p.stdout.strip() else {}


def cli_region() -> str:
    """The aws CLI's own region: $AWS_REGION, $AWS_DEFAULT_REGION, or the
    profile's."""
    region = os.environ.get("AWS_REGION") or os.environ.get("AWS_DEFAULT_REGION")
    if not region:
        p = subprocess.run(["aws", "configure", "get", "region"], capture_output=True, text=True)
        region = p.stdout.strip()
    if not region:
        sys.exit(f"no AWS region: aws_regions or aws_region in {CONFIG}, $AWS_REGION, or the profile's")
    return region


def recorded_regions() -> set[str]:
    """Every region this checkout's farm has launched in (REGIONS)."""
    try:
        return set(REGIONS.read_text().split())
    except FileNotFoundError:
        return set()


def record_region(region: str) -> None:
    if region not in recorded_regions():
        REGIONS.parent.mkdir(parents=True, exist_ok=True)
        with REGIONS.open("a") as f:
            f.write(region + "\n")
            f.flush()
            os.fsync(f.fileno())


def in_regions(fn, regions: list[str]) -> dict[str, object]:
    """fn(region) in each region at once: what it returned, or the
    exception it raised."""
    with cf.ThreadPoolExecutor(max_workers=max(1, len(regions))) as ex:
        futs = {r: ex.submit(fn, r) for r in regions}
    return {r: f.exception() or f.result() for r, f in futs.items()}


def in_regions_or_exit(fn, regions: list[str]) -> dict[str, object]:
    """in_regions, raising the first region's error."""
    out = in_regions(fn, regions)
    for r, v in out.items():
        if isinstance(v, BaseException):
            if isinstance(v, (SystemExit, KeyboardInterrupt)):
                raise v
            sys.exit(f"{r}: {v}")
    return out


def tag_of(inst: dict, key: str) -> str | None:
    return next((t["Value"] for t in inst.get("Tags", []) if t["Key"] == key), None)


def in_run(inst: dict, matrix: str) -> bool:
    """Whether the instance is a run's that includes the matrix."""
    run = tag_of(inst, TAG) or ""
    return matrix == run or matrix in run.split("+") or matrix in run_matrices(run)


def farm_instances(region: str, run: str | None) -> list[dict]:
    flt = f"Name=tag:{TAG},Values={run}" if run else f"Name=tag-key,Values={TAG}"
    r = aws(
        region, "ec2", "describe-instances", "--filters", flt,
        "Name=instance-state-name,Values=pending,running,stopping,stopped,shutting-down",
    )
    return [i for res in r["Reservations"] for i in res["Instances"]]


def end_reason(region: str, iid: str, inst: dict | None) -> str | None:
    """Why an instance ended (its StateReason code), from its listing, or
    asked for by id once it's gone from it."""
    if inst is None:
        try:
            got = aws(region, "ec2", "describe-instances", "--instance-ids", iid)
            inst = got["Reservations"][0]["Instances"][0]
        except (AwsError, IndexError, KeyError):
            return None
    return inst.get("StateReason", {}).get("Code")


def terminate(region: str, ids: list[str]) -> None:
    if ids:
        aws(region, "ec2", "terminate-instances", "--instance-ids", *ids)


def ensure_key(region: str, key: Path) -> str:
    name = f"{TAG}-{key.name}"
    try:
        aws(region, "ec2", "describe-key-pairs", "--key-names", name)
    except AwsError as e:
        if e.code != "InvalidKeyPair.NotFound":
            raise
        try:
            aws(
                region, "ec2", "import-key-pair", "--key-name", name,
                "--public-key-material", f"fileb://{key}.pub",
            )
        except AwsError as e:
            # A try after one that went through unanswered (aws_cli).
            if e.code != "InvalidKeyPair.Duplicate":
                raise
        log(f"{region}: imported {key}.pub as the key pair {name}")
    return name


def network(region: str) -> tuple[str, dict[str, str]]:
    """The VPC of the region's public subnets, and a subnet per zone."""
    subnets = aws(
        region, "ec2", "describe-subnets", "--filters", "Name=map-public-ip-on-launch,Values=true"
    )["Subnets"]
    if not subnets:
        sys.exit(f"{region}: no subnet maps public IPs on launch")
    vpc = sorted(s["VpcId"] for s in subnets)[0]
    zones: dict[str, str] = {}
    for s in sorted(subnets, key=lambda s: s["SubnetId"]):
        if s["VpcId"] == vpc:
            zones.setdefault(s["AvailabilityZone"], s["SubnetId"])
    return vpc, zones


def public_cidr() -> str:
    ip = urllib.request.urlopen("https://checkip.amazonaws.com", timeout=10).read().decode().strip()
    return f"{ip}/32"


def ensure_sg(region: str, vpc: str, cidr: str) -> str:
    def find() -> list[dict]:
        return aws(
            region, "ec2", "describe-security-groups", "--filters",
            f"Name=group-name,Values={TAG}", f"Name=vpc-id,Values={vpc}",
        )["SecurityGroups"]

    groups = find()
    if not groups:
        try:
            groups = [{"GroupId": aws(
                region, "ec2", "create-security-group", "--group-name", TAG,
                "--description", "sim farm: SSH from the controller", "--vpc-id", vpc,
            )["GroupId"], "IpPermissions": []}]
        except AwsError as e:
            # A try after one that went through unanswered (aws_cli).
            if e.code != "InvalidGroup.Duplicate":
                raise
            # The describe can lag the create (EC2 is eventually consistent).
            groups = find()
            if not groups:
                time.sleep(5)
                groups = find()
            if not groups:
                raise RuntimeError(f"{region}: the security group {TAG} exists (InvalidGroup.Duplicate), "
                                   f"yet no describe of {vpc}'s finds it")
        log(f"{region}: created the security group {TAG} ({groups[0]['GroupId']})")
    sg, perms = groups[0]["GroupId"], groups[0]["IpPermissions"]
    if not any(
        p.get("FromPort") == 22 and any(r["CidrIp"] == cidr for r in p.get("IpRanges", []))
        for p in perms
    ):
        try:
            aws(
                region, "ec2", "authorize-security-group-ingress", "--group-id", sg,
                "--protocol", "tcp", "--port", "22", "--cidr", cidr,
            )
            log(f"{region}: {TAG} admits SSH from {cidr}")
        except AwsError as e:
            if e.code != "InvalidPermission.Duplicate":
                raise
    return sg


def image(region: str) -> tuple[str, str]:
    imgs = aws(
        region, "ec2", "describe-images", "--owners", UBUNTU_OWNER, "--filters",
        f"Name=name,Values={UBUNTU_IMAGE}", "Name=state,Values=available",
        "Name=architecture,Values=x86_64",
    )["Images"]
    if not imgs:
        sys.exit(f"{region}: no image matches {UBUNTU_IMAGE}")
    img = max(imgs, key=lambda i: i["CreationDate"])
    return img["ImageId"], img["RootDeviceName"]


def spot_quota(region: str) -> int | None:
    try:
        q = aws(
            region, "service-quotas", "get-service-quota", "--service-code", "ec2",
            "--quota-code", SPOT_QUOTA,
        )
        return int(q["Quota"]["Value"])
    except AwsError:
        return None


def spot_vcpus_outside(region: str, mine: set[str], tokens: Collection[str] = ()) -> tuple[int, dict[str, dict]]:
    """The spot vCPUs the region's quota counts, but for the instances
    `mine` and the pending or running ones launched by the client tokens
    `tokens` (the run's lost launches, Region.lost); and every instance a
    token launched, by its token. Instances shutting down still count."""
    r = aws(
        region, "ec2", "describe-instances", "--filters", "Name=instance-lifecycle,Values=spot",
        "Name=instance-state-name,Values=pending,running,shutting-down",
    )
    total, found = 0, {}
    for res in r["Reservations"]:
        for i in res["Instances"]:
            if (token := i.get("ClientToken")) in tokens:
                found[token] = i
                if i["State"]["Name"] in ("pending", "running"):
                    continue
            if i["InstanceId"] not in mine:
                c = i["CpuOptions"]
                total += c["CoreCount"] * c["ThreadsPerCore"]
    return total, found


@dataclasses.dataclass(frozen=True)
class Spec:
    vcpus: int
    cores: int
    mem_gib: float
    slots: int


@dataclasses.dataclass(frozen=True)
class Pool:
    type: str
    zone: str
    subnet: str
    spec: Spec
    price: float
    region: str
    speed: float = 1.0  # a slot's work, its CPU generation's (speeds)

    @property
    def per_work(self) -> float:
        return self.price / (self.spec.slots * self.speed)

    @property
    def key(self) -> tuple[str, str]:
        return (self.type, self.zone)


@dataclasses.dataclass(eq=False)
class Region:
    """A region the run launches in: what its instances launch with, its
    pools, and its share of its spot quota (None until read); and the
    client tokens of its failed launches that may have launched all the
    same, each with its launch's pool and when it failed, until a budget
    reading finds the instance or LOST_LAUNCH_S has passed."""

    name: str
    key_name: str
    zones: dict[str, str]  # zone -> subnet
    sg: str
    ami: tuple[str, str]
    pools: list[Pool] = dataclasses.field(default_factory=list)
    budget: int | None = None
    next_budget: float = 0.0
    lost: dict[str, tuple[Pool, float]] = dataclasses.field(default_factory=dict)


@dataclasses.dataclass(frozen=True)
class Testbed:
    """A testbed run's hosts: one slot each, of exactly `cores` cores."""

    cores: int
    mem_gib: float


def specs(region: str, slot_mem_gib: float, types: list[str] | None = None,
          families: list[str] = (), min_vcpus: int = 0, max_cores: int = 1 << 30,
          testbed: Testbed | None = None) -> dict[str, Spec]:
    if types is not None:
        flt = ["Name=instance-type,Values=" + ",".join(types)]
    else:
        flt = [
            "Name=instance-type,Values=" + ",".join(f"{f}.*" for f in families),
            "Name=processor-info.supported-architecture,Values=x86_64",
            "Name=bare-metal,Values=false",
        ]
    out = {}
    for t in aws(region, "ec2", "describe-instance-types", "--filters", *flt)["InstanceTypes"]:
        v = t["VCpuInfo"]["DefaultVCpus"]
        c = t["VCpuInfo"].get("DefaultCores", v)
        mem = t["MemoryInfo"]["SizeInMiB"] / 1024
        if testbed is not None:
            if types is not None or (c == testbed.cores and mem >= testbed.mem_gib):
                out[t["InstanceType"]] = Spec(v, c, mem, 1)
            continue
        if v < min_vcpus or c > max_cores:
            continue
        slots = min(c, int((mem - SYSTEM_GIB) // slot_mem_gib))
        if slots >= 1:
            out[t["InstanceType"]] = Spec(v, c, mem, slots)
    return out


def pool_order(p: Pool) -> tuple:
    return (p.per_work, p.spec.vcpus / p.spec.slots, p.type, p.zone)


def pool_vcpus(hosts: list) -> collections.Counter:
    """The vCPUs of `hosts` not lost, by pool."""
    per_pool = collections.Counter()
    for h in hosts:
        if h.state != "lost":
            per_pool[(h.type, h.zone)] += h.spec.vcpus
    return per_pool


def cheapest(pools: list[Pool], rooms: dict[str, float], caps: dict[str, float],
             per_pool: collections.Counter, deficit: float, pinned: str | None = None) -> Pool | None:
    """The pool to launch in for `deficit` of capacity (slots times their
    speed): of those with space in their region's room and under their cap
    (vCPUs; one instance always fits the cap), the one whose price per
    capacity it would fill is least, in any region, then whose quota's
    vCPUs per slot: as the queue drains, smaller types. A testbed run's
    first type comes first, so its hosts are alike."""
    return min(
        (
            p for p in pools
            if p.spec.vcpus <= rooms[p.region]
            and per_pool[p.key] + p.spec.vcpus <= max(caps[p.region], p.spec.vcpus)
        ),
        key=lambda p: (
            pinned is not None and p.type != pinned,
            p.price / min(p.spec.slots * p.speed, deficit), p.spec.vcpus / p.spec.slots,
        ),
        default=None,
    )


def tail_waits(busy: list[float], tail: float) -> list[float]:
    """Each host's wait past its own jobs for the downlink's `tail` past
    the longest host's (Run.testbed_estimate), the hosts busy for
    `busy`: the j-th of the n working ones in the order their jobs end
    waits j/n of the tail, or, if less, the share of the span its jobs
    end at. A host with no jobs waits none; none waits more than the
    tail."""
    working = sorted((k for k in range(len(busy)) if busy[k]), key=lambda k: busy[k])
    span = max(busy, default=0.0)
    waits = [0.0] * len(busy)
    for j, k in enumerate(working, 1):
        waits[k] = tail * min(j / len(working), busy[k] / span)
    return waits


def plan_fleet(pools: list[Pool], budgets: dict[str, int], max_vcpus: int | None,
               want: float, testbed: bool = False) -> list[Pool]:
    """The instances a run launches for `want` of capacity, as Run.scale
    picks them, if every pool had room for them; a testbed run's (one
    group a host, `want` the groups) of the first's type first, where its
    pools have room."""
    used: collections.Counter = collections.Counter()
    per_pool: collections.Counter = collections.Counter()
    out = []
    while want > 0:
        total = sum(used.values())
        rooms = {
            r: b - used[r] if max_vcpus is None else min(b - used[r], max_vcpus - total)
            for r, b in budgets.items()
        }
        caps = {r: (b if max_vcpus is None else min(b, max_vcpus)) / 2 for r, b in budgets.items()}
        p = cheapest(pools, rooms, caps, per_pool, want, out[0].type if testbed and out else None)
        if p is None or (not testbed and out and want < p.spec.slots * p.speed / 2):
            break
        out.append(p)
        used[p.region] += p.spec.vcpus
        per_pool[p.key] += p.spec.vcpus
        want -= 1 if testbed else p.spec.slots * p.speed
    return out


def testbed_model_s(env: dict[str, str], tables: bool) -> float:
    """A testbed job's wall by run.sh's own timing, in seconds: its
    containers' lead (8 s and 1.5 s a node past four; with a browser,
    20 s and 1 s a browser more), the stream's SECS (180 by default) and
    its 15 s tail, and TABLES_S for its tables."""
    nodes = int(env.get("VIEWERS", "3")) + 1
    kinds = env.get("KINDS", "").split()
    browsers = sum(1 for i in range(nodes) if i < len(kinds) and kinds[i] != "native")
    lead = 8000 + 1500 * max(nodes - 4, 0) + (20000 + 1000 * browsers if browsers else 0)
    return lead / 1000 + int(env.get("SECS", "180")) + 15 + (TABLES_S if tables else 0)


def pools(region: str, slot_mem_gib: float, families: list[str], max_cores: int,
          zones: dict[str, str], testbed: Testbed | None = None) -> list[Pool]:
    if testbed is not None:
        sp = specs(region, 0, families=families, testbed=testbed)
    else:
        sp = specs(region, slot_mem_gib, families=families, min_vcpus=32, max_cores=max_cores)
    if not sp:
        return []
    names = sorted(sp)
    offered = {
        (o["InstanceType"], o["Location"])
        for o in aws(
            region, "ec2", "describe-instance-type-offerings", "--location-type", "availability-zone",
            "--filters", "Name=instance-type,Values=" + ",".join(names),
            "Name=location,Values=" + ",".join(zones),
        )["InstanceTypeOfferings"]
    }
    now = datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%S")
    prices: dict[tuple[str, str], float] = {}
    for r in aws(
        region, "ec2", "describe-spot-price-history", "--product-descriptions", "Linux/UNIX",
        "--start-time", now, "--instance-types", *names,
        "--filters", "Name=availability-zone,Values=" + ",".join(zones),
    )["SpotPriceHistory"]:
        prices.setdefault((r["InstanceType"], r["AvailabilityZone"]), float(r["SpotPrice"]))
    out = [
        Pool(t, z, zones[z], sp[t], prices[(t, z)], region)
        for (t, z) in offered if (t, z) in prices
    ]
    out.sort(key=pool_order)
    return out


# EC2's limit on an instance's user data, before its base64.
USER_DATA_MAX = 16384


def link_check(testbeds: dict[str, Path]) -> str:
    """A testbed host's link check (user-data.sh runs it): each testbed's
    hack/testbed/linkcheck.sh, rendered here as a host runs run.sh (from
    the testbed's hack/testbed, each artifact's variable set to its path
    under artifacts/), so a host builds what each arm builds and parses no
    link spec itself. `testbeds` maps a label (the arms) to an unpacked
    bundle. Their modules go on one line and their trees each once, in
    order. One that fails to render, or renders no module or no tree,
    stops the run; one without a linkcheck.sh (from before it) goes
    unchecked, said here, and with none the check is empty."""
    modules: dict[str, None] = {}
    trees: dict[str, None] = {}
    for label, root in testbeds.items():
        script = root / TESTBED / "linkcheck.sh"
        if not script.is_file():
            log(f"{label}: its bundle has no {TESTBED}/linkcheck.sh, so a host checks none of its links")
            continue
        env = dict(os.environ)
        arts = root / "artifacts"
        if arts.is_dir():
            env.update({a.name: str(a) for a in arts.iterdir() if a.suffix != ".stamp"})
        p = subprocess.run(["bash", str(script)], capture_output=True, text=True, env=env)
        if p.returncode:
            sys.exit(f"{label}: {TESTBED}/linkcheck.sh failed: {p.stderr.strip()}")
        mods: list[str] = []
        blocks: list[list[str]] = []
        for line in p.stdout.splitlines():
            if line.startswith("modules ") and not blocks:
                mods += line.split()[1:]
            elif line.startswith("tree "):
                blocks.append([line])
            elif blocks:
                blocks[-1].append(line)
            elif line.strip():
                sys.exit(f"{label}: {TESTBED}/linkcheck.sh: {line!r} before its first tree")
        if not mods or not blocks:
            sys.exit(f"{label}: {TESTBED}/linkcheck.sh renders no {'module' if not mods else 'tree'}")
        modules.update(dict.fromkeys(mods))
        trees.update(dict.fromkeys("".join(f"{ln}\n" for ln in b) for b in blocks))
    if not trees:
        return ""
    return f"modules {' '.join(modules)}\n" + "".join(trees)


def user_data(minutes: int, check: str | None) -> str:
    """The instances' boot script, user-data.sh, filled in: its lifetime,
    and on a testbed host (`check` not None) its link check (link_check's,
    gzipped, base64)."""
    text = (
        (HERE / "user-data.sh").read_text()
        .replace("@MINUTES@", str(minutes))
        .replace("@DOCKER@", "0" if check is None else "1")
        .replace("@CHECK_GZ@", base64.encodebytes(gzip.compress((check or "").encode(), mtime=0)).decode().strip())
    )
    if len(text.encode()) > USER_DATA_MAX:
        sys.exit(f"user-data.sh is {len(text.encode())} bytes filled in, past EC2's {USER_DATA_MAX}")
    return text


def launch(run: str, pool: Pool, region: Region, user_data: Path) -> str:
    """Launches a spot instance of `pool` for `run`, its id. A throttle
    fails at once (THROTTLE_ERRORS), for Run.scale to back the region off
    rather than ask again here. A launch that failed after a try went
    unanswered may have launched all the same: the instance its client
    token finds is kept and boots as a launched one does. So may one whose
    last answer is a throttle or a service-side error (aws_transient): the
    CLI says only its last attempt's error, and an earlier attempt of the
    same invocation may have gone through unanswered. Such a failure
    carries its client token (AwsError.token) when the describe misses
    (it lags, or it too goes unanswered) or isn't made (no try was seen
    unanswered, and a throttled region would throttle it too); Run.scale
    keeps it for the region's budget readings to look for (Run.take_lost),
    so the describe makes one try, not aws_cli's four, after the launch
    held the tick for minutes. A final answer (no capacity, the quota, a
    bad request) with no try seen unanswered launched nothing: a retry of
    a token that went through answers as the first did."""
    tags = f"{{Key={TAG},Value={run}}},{{Key=Name,Value=sim-farm-{run}}}"
    token = uuid.uuid4().hex
    try:
        return launch_once(region, pool, tags, user_data, token)
    except AwsError as e:
        if not (e.unanswered or aws_transient(str(e))):
            raise
        e.token = token
        if not e.unanswered:
            raise
        why = e.code or "no answer"
        try:
            got = aws(region.name, "ec2", "describe-instances", "--filters", f"Name=client-token,Values={token}",
                      retry=False)
        except AwsError as d:
            log(f"{region.name}: a launch unanswered, then {why}; finding what its client token launched: "
                f"{d.code or 'no answer'}")
            raise e from None
        ids = [
            i["InstanceId"] for res in got.get("Reservations", []) for i in res.get("Instances", [])
            if i["State"]["Name"] in ("pending", "running")
        ]
        if not ids:
            raise
        log(f"{region.name}: a launch unanswered, then {why}, launched {ids[0]} (its client token); keeping it")
        return ids[0]


def launch_once(region: Region, pool: Pool, tags: str, user_data: Path, token: str) -> str:
    """launch's run-instances, its client token `token` on every try."""
    r = aws(
        region.name, "ec2", "run-instances", "--count", "1",
        "--image-id", region.ami[0], "--instance-type", pool.type, "--subnet-id", pool.subnet,
        "--security-group-ids", region.sg, "--key-name", region.key_name,
        "--instance-market-options", json.dumps({
            "MarketType": "spot",
            "SpotOptions": {"SpotInstanceType": "one-time", "InstanceInterruptionBehavior": "terminate"},
        }),
        "--instance-initiated-shutdown-behavior", "terminate",
        "--block-device-mappings", json.dumps([{
            "DeviceName": region.ami[1],
            "Ebs": {"VolumeSize": 16, "VolumeType": "gp3", "DeleteOnTermination": True},
        }]),
        "--metadata-options", "HttpTokens=required,HttpEndpoint=enabled",
        "--tag-specifications", f"ResourceType=instance,Tags=[{tags}]", f"ResourceType=volume,Tags=[{tags}]",
        "--user-data", f"file://{user_data}",
        "--client-token", token,
        final=THROTTLE_ERRORS,
    )
    return r["Instances"][0]["InstanceId"]


# --- hosts --------------------------------------------------------------


@dataclasses.dataclass(frozen=True)
class BootFail:
    """A launched instance's failed boot (Run.boot_failed): when, and its
    type, zone and region, named as a Host's are."""

    at: float
    type: str
    zone: str
    region: str


@dataclasses.dataclass(frozen=True)
class BootSkip:
    """A scope failed boots skip (Run.boot_failed): until when, when it was
    last set, and for how long."""

    until: float
    at: float
    length: float


def span(s: float) -> str:
    """A skip's or a window's length as the log says it."""
    return f"{s / 60:g} min" if s >= 60 else f"{s:g} s"


@dataclasses.dataclass(eq=False)
class Host:
    id: str
    type: str
    zone: str
    spec: Spec
    price: float
    launched: float
    # booting -> ready, or adopting -> ready; lost at the end.
    state: str = "booting"
    ip: str | None = None
    boot: cf.Future | None = None
    assigned: dict[str, Item] = dataclasses.field(default_factory=dict)
    acks: list[str] = dataclasses.field(default_factory=list)
    failing_since: float | None = None
    ended: float | None = None
    note: str | None = None  # why its worker waits, as it last said
    region: str = ""
    # Its boot's steps: running with an address, SSH answering, the worker
    # started, and ready (its canary passed, for a new one of test jobs).
    running_at: float | None = None
    ssh_at: float | None = None
    # Its binaries in place, and how they came (s3 or scp).
    bins_at: float | None = None
    bins_via: str = ""
    up_at: float | None = None
    ready_at: float | None = None
    busy_s: float = 0.0  # its jobs' walls, summed
    adopted: bool = False
    # Launched by a launch of this run whose answer was lost, and found by
    # its client token minutes later (Run.take_lost): it boots as a launched
    # one, canary and all, and counts in its pool's failed boots, but its
    # boot's time, from its launch, holds that wait, so none is taken from it
    # (boot_s).
    found: bool = False
    speed: float = 1.0  # a slot's work (speeds)
    # Its spot interruption notice, and whether AWS has reclaimed it since
    # (True: it ended as a spot termination), or it ended otherwise or the
    # run terminated it after all (False).
    interrupted: float | None = None
    reclaimed: bool | None = None
    end_code: str | None = None  # how it ended, as AWS tells (StateReason)
    # Draining (test jobs; a testbed host too, once its store broke): when
    # it ends (AWS takes it, its --hours end, its store's drain is over),
    # the queued jobs it gave back for the next sync to drop, the jobs it
    # gave back (the running ones, left to its worker, which kills them,
    # and the queued ones dropped), whose `requeue` results and listings
    # are no longer its own, and the rows it sent meanwhile.
    deadline: float | None = None
    drop: list[str] = dataclasses.field(default_factory=list)
    given: set[str] = dataclasses.field(default_factory=set)
    drained: int = 0
    # The jobs its worker ran at the last sync, and its finished testbed
    # runs whose out dirs weren't here yet, each its result as reported, by
    # wid (exchange's `held`).
    running: set[str] = dataclasses.field(default_factory=set)
    held: dict[str, dict] = dataclasses.field(default_factory=dict)
    # Its store (worker.py): the stored jobs whose flush hasn't landed, by
    # wid, each flush's index lines waiting for it, the flushes landed (with
    # their records), and those to ack; whether it's asked to flush; its
    # store's last error.
    stored: dict[str, int] = dataclasses.field(default_factory=dict)
    unlanded: dict[int, list] = dataclasses.field(default_factory=dict)
    landed: dict[int, dict | None] = dataclasses.field(default_factory=dict)
    flush_acks: list[int] = dataclasses.field(default_factory=list)
    flush_wanted: bool = False
    store_error: str | None = None
    # Its store broke (sync's store `broken`): why. The host drains until
    # its worker ends itself (worker.BROKEN_GRACE_S) or its deadline.
    broken: str | None = None
    # The run stopping short (wind_down): when it's to have flushed by.
    wind_down: float | None = None
    # Its worker's S3 POSTs by flush (sync's `s3`, and a lost one's landed
    # flushes by their manifests), and what the ledger has of them.
    s3_flushes: dict[str, dict] = dataclasses.field(default_factory=dict)
    s3_counted: tuple | None = None
    # --local: its worker's dir.
    dir: Path | None = None

    @property
    def slots(self) -> int:
        return self.spec.slots

    @property
    def capacity(self) -> float:
        return self.spec.slots * self.speed

    @property
    def hourly(self) -> float:
        return self.price + INSTANCE_EXTRA_HOURLY

    def ends_itself(self) -> bool:
        """Draining to an end the run leaves to AWS (a spot notice's) or
        to the instance (its --hours end's shutdown), which the run doesn't
        terminate; one whose store broke, without a notice, it terminates."""
        return self.deadline is not None and (self.broken is None or self.interrupted is not None)

    def billed(self) -> bool:
        """Whether AWS bills it: not if it reclaimed it in its first hour."""
        return not (
            self.interrupted is not None and self.reclaimed is not False
            and self.interrupted - self.launched < 3600
        )

    def cost(self, now: float) -> float:
        if not self.billed():
            return 0.0
        return self.hourly * max(MIN_BILLED_S, (self.ended or now) - self.launched) / 3600

    def boot_s(self) -> float | None:
        """Launch to ready, for an instance this run launched and tracked
        from its launch."""
        return None if self.ready_at is None or self.adopted or self.found else self.ready_at - self.launched

    def steps(self) -> str:
        """Its boot's steps, in seconds after its launch."""
        marks = [
            ("running", self.running_at), ("SSH", self.ssh_at),
            (f"binaries ({self.bins_via})", self.bins_at),
            ("started", self.up_at), ("ready", self.ready_at),
        ]
        return ", ".join(f"{name} +{t - self.launched:.0f} s" for name, t in marks if t is not None)


@dataclasses.dataclass
class S3Use:
    """S3 requests and bytes: Requests-Tier1 (PUT, POST, LIST, a multipart
    upload's parts) and Tier2 (GET, HEAD) by what made them, the bytes into
    the bucket by the region they came from ("here": this host), the bytes
    out of it by where they went ("internet": this host), and the bytes it
    keeps (S3_KEPT_DAYS). `region` is the bucket's."""

    region: str = ""
    tier1: collections.Counter = dataclasses.field(default_factory=collections.Counter)
    tier2: collections.Counter = dataclasses.field(default_factory=collections.Counter)
    up: collections.Counter = dataclasses.field(default_factory=collections.Counter)
    down: collections.Counter = dataclasses.field(default_factory=collections.Counter)
    stored: int = 0

    @staticmethod
    def of(rec: dict) -> "S3Use":
        return S3Use(rec.get("region", ""), *(collections.Counter(rec.get(k) or {})
                                              for k in ("tier1", "tier2", "up", "down")), rec.get("stored", 0))

    def rec(self) -> dict:
        return {"region": self.region, "tier1": dict(self.tier1), "tier2": dict(self.tier2),
                "up": dict(self.up), "down": dict(self.down), "stored": self.stored}

    def add(self, o: "S3Use") -> None:
        self.region = self.region or o.region
        for a, b in ((self.tier1, o.tier1), (self.tier2, o.tier2), (self.up, o.up), (self.down, o.down)):
            a.update(b)
        self.stored += o.stored

    def less(self, o: "S3Use") -> "S3Use":
        """This use less `o`'s (a running total less an earlier one of it),
        none of it below 0."""
        return S3Use(self.region or o.region, self.tier1 - o.tier1, self.tier2 - o.tier2, self.up - o.up,
                     self.down - o.down, max(0, self.stored - o.stored))

    def __bool__(self) -> bool:
        return any((self.tier1, self.tier2, self.up, self.down, self.stored))

    def cross(self) -> int:
        """The bytes that crossed regions, either way."""
        return (sum(n for r, n in self.up.items() if r not in ("here", self.region))
                + sum(n for r, n in self.down.items() if r not in ("internet", self.region)))

    def cost(self) -> float:
        return (sum(self.tier1.values()) * S3_TIER1 + sum(self.tier2.values()) * S3_TIER2
                + self.cross() / GB * S3_INTER_REGION_GB + self.down["internet"] / GB * S3_INTERNET_GB
                + self.stored / GB * S3_STORAGE_GB_MONTH * S3_KEPT_DAYS / 30)

    def text(self) -> str:
        mb = lambda n: f"{n / 1e6:.1f} MB"
        return (f"${self.cost():.4f}: {sum(self.tier1.values())} PUT/POST/LIST, {sum(self.tier2.values())} GET/HEAD; "
                f"{mb(sum(self.up.values()))} in ({mb(sum(n for r, n in self.up.items() if r not in ('here', self.region)))} "
                f"from other regions), {mb(self.down['internet'])} out to here, "
                f"{mb(sum(n for r, n in self.down.items() if r not in ('internet', self.region)))} to other regions")


def s3_record(run: str, source: str, use: S3Use, host: str | None = None) -> None:
    """A line of the S3 ledger (S3_LEDGER)."""
    rec = {"run": run, "at": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"), "source": source}
    if host is not None:
        rec["host"] = host
    append_jsonl(S3_LEDGER, [{**rec, **use.rec()}])


def s3_uses(since: datetime.datetime | None = None) -> dict[str, list[tuple[datetime.datetime, S3Use]]]:
    """Each run's S3 use from the ledger, (when, use) a line: the
    controller's and the pulls' lines as they are, and an instance's last
    (largest) running total. With `since`, only what the lines from then
    on add: an instance's total less its largest before then (one a
    controller adopted)."""
    by: dict[str, list] = collections.defaultdict(list)
    hosts: dict[tuple[str, str], tuple] = {}
    before: dict[tuple[str, str], tuple] = {}
    for r in read_jsonl(S3_LEDGER):
        at = datetime.datetime.fromisoformat(r["at"]).astimezone()
        use = S3Use.of(r)
        early = since is not None and at < since
        if r.get("source") == "host":
            key = (r["run"], r.get("host", ""))
            size = sum(use.tier1.values()) + sum(use.up.values())
            into = before if early else hosts
            if key not in into or size >= into[key][0]:
                into[key] = (size, at, use)
        elif not early:
            by[r["run"]].append((at, use))
    for key, (_, at, use) in hosts.items():
        by[key[0]].append((at, use.less(before[key][2]) if key in before else use))
    return by


def s3_total(run: str, since: datetime.datetime | None = None) -> S3Use:
    """Run `run`'s S3 use (s3_uses'): every run of its name's, or with
    `since` what it used from then on."""
    total = S3Use()
    for _, use in s3_uses(since).get(run, []):
        total.add(use)
    return total


def cli_parts(size: int) -> int:
    """The requests the aws CLI makes to move a file of `size` bytes: one,
    or past CLI_PART a part each."""
    return 1 if size < CLI_PART else math.ceil(size / CLI_PART)


class Binaries:
    """The run's binaries in S3 (--s3-bucket), for instances to fetch by
    presigned URL rather than over this host's uplink: each uploaded once
    under bins/ by its sha256 (a name says what a binary was built from,
    not its bytes: checkouts build it apart), and left for the bucket's
    lifecycle rule to expire. A URL lasts BIN_URL_S, and each boot signs
    its own."""

    def __init__(self, bucket: str, region: str, count) -> None:
        self.bucket, self.region = bucket, region
        self.sha: dict[str, str] = {}
        # count(**S3Use's counters): the requests it makes and the bytes it
        # moves, the run's (Run.s3_count).
        self.count = count

    def key(self, name: str) -> str:
        return f"bins/{self.sha[name]}"

    def s3(self, name: str) -> str:
        return f"s3://{self.bucket}/{self.key(name)}"

    def upload(self, names: list[str]) -> None:
        """Puts each binary the bucket lacks, all at once, and notes every
        one's sha256 for the instances to check."""
        def one(name: str) -> bool:
            self.sha[name] = hashlib.sha256((BIN / name).read_bytes()).hexdigest()
            p = aws_cli(["aws", "s3api", "head-object", "--bucket", self.bucket, "--key", self.key(name),
                         "--region", self.region])
            self.count(tier2={"bin_head": 1})
            if p.returncode == 0:
                return False
            if "(404)" not in p.stderr and "Not Found" not in p.stderr:
                raise RuntimeError(f"head {self.s3(name)}: {p.stderr.strip()}")
            size = (BIN / name).stat().st_size
            p = aws_cli(["aws", "s3", "cp", str(BIN / name), self.s3(name), "--region", self.region,
                         "--only-show-errors"])
            # A multipart upload: its parts, and its start and end.
            self.count(tier1={"bin_put": cli_parts(size) + (2 if size >= CLI_PART else 0)}, up={"here": size})
            if p.returncode:
                raise RuntimeError(f"upload {self.s3(name)}: {p.stderr.strip()}")
            return True

        with cf.ThreadPoolExecutor(max_workers=max(1, len(names))) as ex:
            put = sum(ex.map(one, names))
        log(f"binaries in {self.bucket}: {put} uploaded, {len(names) - put} there already")

    def fetch(self, names: list[str]) -> str:
        """A shell command that fetches the binaries into farm/bin and checks
        them, by URLs signed here (no API call)."""
        steps = []
        for name in names:
            p = aws_cli(["aws", "s3", "presign", self.s3(name), "--expires-in", str(BIN_URL_S), "--region",
                         self.region])
            if p.returncode:
                raise RuntimeError(f"presign {self.s3(name)}: {p.stderr.strip()}")
            url, part = p.stdout.strip(), f"farm/bin/{name}.part"
            steps.append(f"curl -fsS --retry 3 --retry-all-errors -o {part} {shlex.quote(url)}")
            steps.append(f"echo '{self.sha[name]}  {part}' | sha256sum -c --quiet")
            steps.append(f"chmod +x {part} && mv {part} farm/bin/{name}")
        return " && ".join(steps)


class Ssh:
    def __init__(self, key: Path, state: Path) -> None:
        self.key = key
        self.known = state / "known_hosts"
        self.known.mkdir(parents=True, exist_ok=True)
        # The instances' master connections' sockets, under a short path (a
        # socket's is bounded at 108 bytes).
        self.control = Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp") / f"strims-farm-{os.getuid()}"
        self.control.mkdir(mode=0o700, parents=True, exist_ok=True)

    def opts(self, host: Host, master: bool = False) -> list[str]:
        """A connection's options. It rides the instance's master connection
        while one is up, and connects alone if not (ssh takes an option's
        first value, so the master's own comes from here)."""
        return [
            "-i", str(self.key), "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=accept-new",
            "-o", f"UserKnownHostsFile={self.known / host.id}",
            "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15",
            "-o", "ServerAliveCountMax=3", "-o", "LogLevel=ERROR",
            "-o", f"ControlPath={self.control}/%C",
            "-o", f"ControlMaster={'yes' if master else 'no'}",
        ]

    def master(self, host: Host) -> None:
        """Starts the instance's master connection in the background, so a
        sync costs a round trip, not a handshake. It ends CONTROL_PERSIST_S
        after its last use, or when the instance stops answering."""
        subprocess.run(
            ["ssh", *self.opts(host, master=True), "-o", f"ControlPersist={CONTROL_PERSIST_S}", "-fN",
             f"ubuntu@{host.ip}"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=60, check=False,
        )

    def run(self, host: Host, cmd: str, input: str | None = None, timeout: float = 120) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["ssh", *self.opts(host), f"ubuntu@{host.ip}", cmd],
            input=input, capture_output=True, text=True, timeout=timeout,
        )

    def put(self, host: Host, files: list[Path], dest: str) -> None:
        p = subprocess.run(
            ["scp", "-q", *self.opts(host), *map(str, files), f"ubuntu@{host.ip}:{dest}"],
            capture_output=True, text=True, timeout=600,
        )
        if p.returncode:
            raise RuntimeError(f"scp: {p.stderr.strip()}")

    def get(self, host: Host, src: str, dest: Path) -> None:
        p = subprocess.run(
            ["scp", "-q", *self.opts(host), f"ubuntu@{host.ip}:{src}", str(dest)],
            capture_output=True, text=True, timeout=600,
        )
        if p.returncode:
            raise RuntimeError(f"scp: {p.stderr.strip()}")


# --- run ----------------------------------------------------------------


def manifest_at(data: str, region: str | None, use: S3Use) -> dict | None:
    """The manifest of the flush whose data is at `data` (an index line's:
    s3://<bucket>/<prefix>/, or --local's dir), if it's in place, which it
    is once the flush's tables are (written after them): one GET, counted
    in `use`."""
    if not data.startswith("s3://"):
        try:
            return json.loads((Path(data) / "manifest.json").read_text())
        except (OSError, ValueError):
            return None
    bucket, _, prefix = data[len("s3://"):].partition("/")
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "manifest.json"
        p = aws_cli(["aws", "s3api", "get-object", "--bucket", bucket, "--key", f"{prefix}manifest.json",
                     *(["--region", region] if region else []), str(out)])
        use.tier2["manifest_get"] += 1
        if p.returncode:
            return None
        use.down["internet"] += out.stat().st_size
        return json.loads(out.read_text())


def recover_pending(matrices: list[Matrix], run: str, region: str | None) -> None:
    """What a controller that died hard left in its matrices' journals
    (PENDING): a line whose flush has landed since (an instance it left
    flushes what it holds once idle) goes into its matrix's index, as land
    would have written it, unless the matrix has indexed the job since; one
    whose flush hasn't landed waits for a later run, until its data would
    be past RETAIN_S."""
    use = S3Use(region or "")
    found: dict[str, dict | None] = {}
    fresh = time.time() - RETAIN_S
    for m in matrices:
        path = m.state / PENDING
        recs = read_jsonl(path)
        if not recs:
            continue
        have = {(r.get("id"), r.get("key")) for r in read_jsonl(m.state / INDEX)}
        landed, keep = [], []
        for r in recs:
            if (r.get("id"), r.get("key")) in have:
                continue
            if datetime.datetime.fromisoformat(r["at"]).timestamp() < fresh:
                continue
            data = r.get("data") or ""
            if data not in found:
                found[data] = manifest_at(data, region, use) if data else None
            (landed if found[data] is not None else keep).append(r)
            have.add((r.get("id"), r.get("key")))
        # The index first: a journal rewritten before it would lose them.
        append_jsonl(m.state / INDEX, [
            {**{k: v for k, v in r.items() if k != "row"}, "reads": None, "row": r["row"]} for r in landed
        ])
        write_jsonl(path, keep)
        if landed or keep:
            print(f"{m.name}: {len(landed)} jobs a controller that stopped short left were in place and are "
                  f"indexed now" + (f"; {len(keep)} wait for their flushes" if keep else ""), file=sys.stderr)
    if use:
        s3_record(run, "controller", use)


def write_jsonl(path: Path, recs: list[dict]) -> None:
    """Replaces a JSON-lines file with `recs` (none: removes it), by a
    rename."""
    if not recs:
        path.unlink(missing_ok=True)
        return
    tmp = path.with_name(f".{path.name}.tmp")
    tmp.write_text("".join(json.dumps(r) + "\n" for r in recs))
    os.replace(tmp, path)


def fetch_error(fut: cf.Future) -> str | None:
    """Why a finished fetch (Run.fetch) failed, or None: it came."""
    if fut.cancelled():
        return "cancelled"
    if fut.exception() is not None:
        return repr(fut.exception())
    return fut.result()


class Run:
    def __init__(self, matrices: list[Matrix], args: argparse.Namespace) -> None:
        self.ms = matrices
        self.name = run_name(matrices)
        self.args = args
        self.local = args.local
        # When this controller started: its S3 is the ledger's from then
        # (account), as a later run of the same matrices shares its name.
        # The ledger stamps whole seconds, so a line of this second is its.
        self.began = datetime.datetime.now(datetime.UTC).replace(microsecond=0)
        # The run's own files; each matrix's rows and log are in its state.
        self.state = FARM / self.name
        self.slot_mem_gib = max(m.slot_mem_gib for m in matrices)
        kinds = {m.kind for m in matrices}
        if len(kinds) > 1:
            sys.exit("testbed matrices run apart from test matrices: they want other instances")
        self.items: dict[str, Item] = {}
        # job id -> its first row: a testbed job's in the run's matrices, a
        # test job's of its key in any matrix, as its first owner's copy.
        self.rows: dict[str, dict] = {}
        # matrix -> what has rows there (ident)
        self.have: dict[str, set[str | tuple[str, str]]] = {}
        # The test jobs whose rows are from matrices outside the run.
        self.earlier: set[str] = set()
        # job id -> the line its row is taken from, as its matrix's index
        # has it, with that matrix (estimate's `taken`).
        self.taken: dict[str, dict] = {}
        jobs = {m.name: m.jobs() for m in matrices}
        counts: collections.Counter = collections.Counter()
        if kinds == {"testbed"}:
            for m in matrices:
                c = collections.Counter()
                for r in read_jsonl(m.state / "rows.jsonl"):
                    self.rows.setdefault(r["id"], r)
                    c[r["id"]] += 1
                self.have[m.name] = set(c)
                counts |= c
        else:
            recover_pending(matrices, self.name, args.s3_region)
            first, mine = row_index({m.name for m in matrices}, getattr(args, "fresh", False))
            bad = bad_keys()
            for m in matrices:
                self.have[m.name] = set(mine[m.name])
                counts |= mine[m.name]
            hits = {}
            # Only lines whose data S3 still holds: older jobs run again.
            fresh = time.time() - RETAIN_S
            for m in matrices:
                for j in jobs[m.name]:
                    if j.key in first and j.key not in bad and first[j.key][3] >= fresh:
                        hits.setdefault(j.id, j)
            places = [first[j.key][:3] for j in hits.values()]
            for j, place, rec in zip(hits.values(), places, rows_at(places)):
                if rec is not None:
                    self.rows[j.id] = copy_row(rec, j, place[0])
                    self.taken[j.id] = {"matrix": place[0], **{k: rec.get(k) for k in TAKEN_FIELDS}}
            # A derived job's row is reused only with the row it took its values from.
            for j in hits.values():
                if j.after and j.after not in self.rows:
                    self.rows.pop(j.id, None)
                    self.taken.pop(j.id, None)
            held = {key for h in self.have.values() for key, _ in h}
            self.earlier = {jid for jid, j in hits.items() if jid in self.rows and j.key not in held}
        # job id -> the job whose item runs it: itself, or for a test job
        # the run's first job of its key (another arm's or matrix's, whose
        # binary is the same bytes)
        self.lead: dict[str, str] = {}
        # the item's job id -> the jobs it runs for, each with its matrix,
        # its own id, arm and commit
        self.owners: dict[str, list[tuple[Matrix, Job]]] = {}
        self.njobs: dict[str, int] = {}
        self.done: set[str] = set()  # wids with a row, or failed for good
        self.attempts: collections.Counter = collections.Counter()
        self.took: dict[str, set[str]] = collections.defaultdict(set)  # job id -> hosts
        self.queue: collections.deque[Item] = collections.deque()
        # job id -> the items that wait for its row
        self.waiting: dict[str, list[Item]] = {}
        self.derived: dict[str, dict[str, str]] = {}  # job id -> what it took from the row
        self.hosts: list[Host] = []
        self.pool = cf.ThreadPoolExecutor(max_workers=SYNC_THREADS)
        # The testbed runs' fetches (fetched), by host and job: no sync waits
        # on one, so a host's slow download holds up no other host's sync.
        # Each failed one's count, when it last failed, and why. The lock
        # makes a check and a start one step (a ^C mid-tick leaves that
        # tick's syncs running beside the wind-down's), and a fetch's end
        # and its host's loss (end_host) another.
        self.fetcher = cf.ThreadPoolExecutor(max_workers=FETCH_THREADS)
        self.fetching: dict[tuple[str, str], cf.Future] = {}
        self.fetch_failed: dict[tuple[str, str], tuple[int, float, str]] = {}
        # Each tarball that came (its transfer's start, end and bytes), for
        # the run's costs.jsonl line, and each run's (bytes, seconds) by
        # host and id until store_testbed takes them into its row.
        self.fetch_spans: list[tuple[float, float, int]] = []
        self.fetch_of: dict[tuple[str, str], tuple[int, float]] = {}
        self.fetch_lock = threading.Lock()
        # The binaries in S3, when the run puts them there (setup_aws).
        self.s3_bins: Binaries | None = None
        # The rows stored since the last flush, by file: written at a tick's
        # end in one append each (an fsync a row held the loop to ~45 rows
        # a second), before the next sync acks them.
        self.pending_rows: dict[Path, list[dict]] = {}
        # The loop's tick, start to start, as it runs (prefetch_s).
        self.tick_s = float(TICK)
        # The instances' boots, a thread each from launch to ready, which
        # wake the loop when they end.
        self.booter = cf.ThreadPoolExecutor(max_workers=64)
        self.launcher = cf.ThreadPoolExecutor(max_workers=MAX_LAUNCHES)
        self.wake = threading.Event()
        self.regions: dict[str, Region] = {}
        self.pools: list[Pool] = []  # every region's, in one ranking
        self.priced = 0.0
        # The regions to look for the run's instances in: its own, and
        # every region the farm has launched in.
        self.sweep: list[str] = []
        # A ^C that came during a launch (held).
        self.holding = False
        self.deferred = False
        self.verified = 0
        self.mismatches = 0
        self.failed = 0
        self.seen: dict[str, list[float]] = collections.defaultdict(list)  # matrix -> walls this run
        self.ran = 0  # rows this run stored, verify copies too
        self.peak_slots = 0
        self.estimated: dict | None = None
        self.boot_prior = past_boot_s("testbed" if matrices[0].kind == "testbed" else "test")
        # The run's instances' failed boots since one of them last passed,
        # and when that was, and the last failure's why (boots_held); their
        # failed boots of the last BOOT_WINDOW_S, when one
        # last passed in each scope, and what failed boots skip, by scope
        # (boot_failed): ("pool", type, zone), ("zone", zone), ("region",
        # region), ("type", type); whether launches wait (scale).
        self.boot_since_pass: list[BootFail] = []
        self.last_pass = float("-inf")
        self.boot_why = ""
        self.boot_fails: list[BootFail] = []
        self.boot_passes: dict[tuple[str, ...], float] = {}
        self.boot_skips: dict[tuple[str, ...], BootSkip] = {}
        self.launches_held = False
        self.stopping = threading.Event()
        self.testbed: Testbed | None = None
        if kinds == {"testbed"}:
            cores = {m.host_cores for m in matrices}
            if len(cores) > 1:
                sys.exit(f"testbed matrices run together want one host_cores, not {sorted(cores)}")
            self.testbed = Testbed(cores.pop(), max(m.host_mem_gib for m in matrices))
        # Whether its hosts keep stores: a test run's always, a testbed
        # run's when its matrices write tables (TABLES_BIN).
        self.stores = self.testbed is None or any("TABLES_BIN" in m.artifacts for m in matrices)
        # A testbed job's place in the queue it went to a host with, and its
        # order there; the type the run's instances take where they can.
        self.seqs: dict[str, int] = {}
        self.order: dict[str, int] = {}
        self.pinned: str | None = None
        # --local's workers, and where their flushes go.
        self.serves: list[subprocess.Popen] = []
        self.sink_dir = Path()
        # The controller's S3 requests and bytes not yet in the ledger
        # (s3_count, flush_s3).
        self.s3_use = S3Use(args.s3_region or "")
        self.s3_lock = threading.Lock()

        def add(item: Item, done: bool) -> None:
            self.items[item.wid] = item
            if done:
                self.done.add(item.wid)
            elif item.job.after:
                # Queued by run(), once the logs are open, if it has its row.
                self.waiting.setdefault(self.waits_on(item.job), []).append(item)
            else:
                self.queue.append(item)

        # One queue, matrix by matrix; a job two matrices share runs once,
        # as does a test job whose key another job of the run has.
        by_key: dict[str, str] = {}
        for m in matrices:
            self.njobs[m.name] = len(jobs[m.name])
            for j in jobs[m.name]:
                lead = self.lead.setdefault(j.id, by_key.setdefault(j.key, j.id) if j.key else j.id)
                own = self.owners.setdefault(lead, [])
                if any(o is m and oj.id == j.id for o, oj in own):
                    continue
                own.append((m, j))
                if len(own) == 1:
                    add(Item(j), j.id in self.rows)
            # The verify copies: the first jobs by id, each of another item,
            # that haven't two rows yet.
            picked: dict[str, Job] = {}
            for j in sorted(jobs[m.name], key=lambda j: j.id) if m.kind == "test" else []:
                if len(picked) == args.verify:
                    break
                picked.setdefault(self.lead[j.id], j)
            for lead, j in picked.items():
                item = Item(self.owners[lead][0][1], "v")
                if item.wid not in self.items:
                    add(item, counts[self.ident(j)] >= 2 and j.id in self.rows)
        firsts = [own[0][1] for own in self.owners.values()]
        self.bins = sorted({j.bin for j in firsts} | {name for j in firsts for _, name in j.files})
        # A test job's index line keeps the fields of its row its matrices
        # read; its tables go to its instance's store, which runs the
        # pinned DuckDB CLI, shipped as one of the run's binaries.
        self.fields = {
            jid: list(dict.fromkeys(f for m, _ in own for f in m.row_fields())) for jid, own in self.owners.items()
        }
        self.duckdb = f"duckdb-{worker.store().DUCKDB_VERSION}"
        # job id -> its expected wall, from past rows. Test jobs run longest
        # first, and before them those no row says, which may be long, so
        # the last to finish are short (a stable sort: otherwise matrix by
        # matrix).
        self.prior: dict[str, float] = {}
        self.prior_old: dict[str, float] = {}  # job id -> its prior's share of rows scaled from another step
        self.speed_ref, self.speeds = None, {}
        if self.testbed is None:
            recs = index_walls()
            self.speed_ref, self.speeds = speeds(recs)
            self.prior, self.prior_old = priors(self.owners, recs, self.speeds)
            self.queue = collections.deque(sorted(
                self.queue, key=lambda i: (i.job.id in self.prior, -self.prior.get(i.job.id, 0))
            ))

    # -- results

    def ident(self, job: Job) -> str | tuple[str, str]:
        """What a matrix has rows of: a testbed job's id, a test job's key
        and id (row_index)."""
        return job.id if job.kind == "testbed" else (job.key, job.id)

    def waits_on(self, job: Job) -> str:
        """The item whose row a derived job waits for: the job it waits on,
        or the one whose item runs that (lead)."""
        return self.lead.get(job.after, job.after)

    def lines(self, m: Matrix) -> Path:
        """A matrix's file of its jobs' lines: a test matrix's index, a
        testbed matrix's rows."""
        return m.state / ("rows.jsonl" if m.kind == "testbed" else INDEX)

    def share_rows(self) -> None:
        """Copies into each matrix the lines it lacks of its jobs, from the
        run's other matrices, and a test job's from any matrix: runs are
        deterministic, so a job runs once for every matrix."""
        n = 0
        for m in self.ms:
            recs = [
                {**self.rows[jid], "arm": j.arm, "commit": j.commit} if j.kind == "testbed"
                else copy_row(self.rows[jid], j, self.rows[jid]["from"])
                for jid, own in self.owners.items()
                for o, j in own
                if o is m and jid in self.rows and self.ident(j) not in self.have[m.name]
            ]
            for r in recs:
                if r.get("kind") == "testbed":
                    self.share_run(r["id"], m)
            append_jsonl(self.lines(m), recs)
            n += len(recs)
        if n:
            log(f"copied {n} rows from earlier runs into the run's matrices" + (
                f", {len(self.earlier)} jobs' from matrices outside the run" if self.earlier else ""))

    def share_run(self, jid: str, m: Matrix) -> None:
        """Copies a testbed job's run dir into m's from a matrix that has it."""
        dest = m.state / "runs" / jid
        src = next((o.state / "runs" / jid for o in self.ms if (o.state / "runs" / jid).is_dir()), None)
        if src is not None and not dest.exists():
            shutil.copytree(src, dest)

    def env_of(self, job: Job) -> dict[str, str]:
        """A job's environment, with what its item took from the row it
        waited for."""
        return {**dict(job.env), **self.derived.get(self.lead.get(job.id, job.id), {})}

    def wire(self, item: Item, host: Host | None = None) -> dict:
        """A job as its worker takes it: a test job's with its key, its
        first owner's matrix and arm, its sim's tables knob, the row fields
        its index line keeps, and how long it's expected to take on
        `host`; the canary keeps its whole row, and stores nothing."""
        j = item.job
        w = {"id": item.wid, "kind": j.kind, "bin": j.bin, "test": j.test, "env": self.env_of(j)}
        if j.kind == "testbed":
            m = self.owners[j.id][0][0] if j.id in self.owners else self.ms[0]
            w["files"] = dict(j.files)
            w["seq"] = self.seqs.get(item.wid, 0)
            # Its provenance, as a test job's index line has it: the arm's
            # commit and its bundle's sha256.
            w.update(matrix=m.name, arm=j.arm, repeat=j.repeat, cell=m.cell, knobs=m.knobs,
                     fields=self.fields.get(j.id, []), commit=j.commit, binary_sha256=bin_hash(j.bin))
            return w
        m = self.owners[j.id][0][0] if j.id in self.owners else self.ms[0]
        w.update(key=j.key, matrix=m.name, arm=j.arm, sim=f"{m.package}:{m.target}", out=OUT_KNOBS.get(m.package),
                 fields=self.fields.get(j.id, []), store=item.copy != "canary")
        if host is not None:
            w["expected_s"] = round(self.expected(item) / host.speed, 1)
        return w

    def release(self, jid: str) -> None:
        """Queues the items that wait for job `jid`'s row, at the head."""
        ready = []
        for item in self.waiting.pop(jid, []):
            if item.job.id not in self.derived:
                owner = self.owners.get(jid)
                took, why = derived_env(item.job, self.rows[jid]["row"], owner[0][0].sim if owner else None)
                if why is not None:
                    self.give_up(None, item, {"error": f"waited on {jid}: {why}"})
                    continue
                self.derived[item.job.id] = took
            ready.append(item)
        self.queue.extendleft(reversed(ready))

    def store_testbed(self, host: Host, item: Item, res: dict) -> None:
        """A testbed run's row, its run dir fetched already (fetched), into
        its place, the first owner's runs/<id>: written now, or with its
        tables in a flush (`flush`), once that lands (land), naming their
        key and source. A runs/<id> there already is a run whose row no
        controller wrote (one stopped before it landed): replaced."""
        self.done.add(item.wid)
        jid = item.job.id
        staged = self.staged(host, item)
        if jid in self.rows:
            log(f"job {jid} ran again on {host.id}; keeping its first run")
            shutil.rmtree(staged, ignore_errors=True)
            return
        if staged.is_dir():
            dest = staged.with_name(jid)
            shutil.rmtree(dest, ignore_errors=True)
            os.replace(staged, dest)
        self.ran += 1
        at = datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds")
        seq = res.get("flush")
        # Its tarball's bytes and the transfer's seconds (fetch), what an
        # estimate's bytes take.
        with self.fetch_lock:
            got = self.fetch_of.pop((host.id, item.wid), None)
        fetch = {"fetch_bytes": got[0], "fetch_s": round(got[1], 3)} if got else {}
        for m, j in self.owners[jid]:
            self.share_run(jid, m)
            rec = {
                "id": j.id,
                "kind": "testbed",
                "arm": j.arm,
                "commit": j.commit,
                "env": self.env_of(j),
                "repeat": j.repeat,
                "group": j.group,
                "order": self.order.get(item.wid),
                "host": host.id,
                "type": host.type,
                "zone": host.zone,
                **{k: res.get(k) for k in ("cpu_model", "kernel", "docker", "started", "wall_s", "exit")},
                "at": at,
                "run_dir": f"runs/{jid}",
                **fetch,
            }
            if seq is not None:
                rec["key"] = res.get("key")
                rec["src"], rec["data"] = self.src_of(host, seq), self.data_of(host, seq)
            rec["row"] = res["row"]
            if seq is None:
                append_jsonl(m.state / "rows.jsonl", [rec])
            else:
                host.unlanded.setdefault(seq, []).append((m.state / "rows.jsonl", rec))
            self.rows.setdefault(jid, rec)
        if seq is not None:
            host.stored[item.wid] = seq
            self.land_jobs(host, seq)
        if res.get("wall_s"):
            self.seen[self.owners[jid][0][0].name].append(res["wall_s"])
        self.release(jid)

    def src_of(self, host: Host, seq: int) -> str:
        """Flush `seq` of `host` as a cache source (hack/sim-db): its
        worker's Store.src."""
        return f"farm/{self.name}/{host.id}/{seq}"

    def data_of(self, host: Host, seq: int) -> str:
        """Where flush `seq` of `host` lands: S3, or --local's dir."""
        if self.local:
            return str(self.sink_dir / self.name / host.id / str(seq))
        return f"s3://{self.args.s3_bucket}/sim-data/{self.name}/{host.id}/{seq}/"

    def store(self, host: Host, item: Item, res: dict) -> None:
        """A test job's row: done now (what waits on it is released, a
        second row is compared), its index lines written once its flush
        lands (land)."""
        if item.job.kind == "testbed":
            self.store_testbed(host, item, res)
            return
        at = datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds")
        seq = res.get("flush")
        recs = []
        for m, j in self.owners[item.job.id]:
            rec = {
                "id": j.id,
                "binary": bin_hash(j.bin),
                "key": j.key,
                "arm": j.arm,
                "commit": j.commit,
                "test": j.test,
                "env": self.env_of(j),
                "copy": item.copy,
                "host": host.id,
                "type": host.type,
                "zone": host.zone,
                "wall_s": res.get("wall_s"),
                "cpu_s": res.get("cpu_s"),
                "max_rss_mb": res.get("max_rss_mb"),
                "at": at,
            }
            if seq is not None:
                rec["src"], rec["data"] = self.src_of(host, seq), self.data_of(host, seq)
            if recs:
                rec["from"] = recs[0][0].name
            rec["row"] = res["row"]
            recs.append((m, rec))
        if seq is None:
            for m, rec in recs:
                self.pending_rows.setdefault(self.lines(m), []).append(rec)
        else:
            host.unlanded.setdefault(seq, []).extend((self.lines(m), rec) for m, rec in recs)
            host.stored[item.wid] = seq
            for m, rec in recs:
                self.pending_rows.setdefault(m.state / PENDING, []).append(rec)
            self.land_jobs(host, seq)
        self.done.add(item.wid)
        self.ran += 1
        if res.get("wall_s"):
            self.seen[self.owners[item.job.id][0][0].name].append(res["wall_s"] * host.speed)
        rec = recs[0][1]
        first = self.rows.setdefault(item.job.id, rec)
        self.release(item.job.id)
        if first is not rec:
            trace = lambda r: r["row"].get("trace")
            reads = lambda r: r["row"].get("reads_hash")
            same_reads = not (reads(first) and reads(rec)) or reads(first) == reads(rec)
            if trace(first) == trace(rec) and same_reads:
                self.verified += 1
            else:
                self.mismatches += 1
                for m, r in recs:
                    append_jsonl(m.state / "mismatches.jsonl", [{"first": first, "again": r}])
                log(f"MISMATCH: job {item.job.id} ({item.job.arm} {dict(item.job.env)}): "
                    f"trace {trace(first)} reads {reads(first)} on {first['host']}, "
                    f"trace {trace(rec)} reads {reads(rec)} on {host.id}")

    def flush_rows(self) -> None:
        """Writes the lines stored since the last flush, one append a file."""
        for path, recs in self.pending_rows.items():
            append_jsonl(path, recs)
        self.pending_rows.clear()

    def land(self, host: Host, seq: int, rec: dict | None) -> None:
        """Flush `seq` of `host` has landed (its record `rec`, None when its
        manifest in S3 tells): its jobs' index lines are written, and their
        results acked."""
        if seq in host.landed:
            return
        host.landed[seq] = rec
        self.land_jobs(host, seq)
        if rec is not None:
            host.flush_acks.append(seq)

    def land_jobs(self, host: Host, seq: int) -> None:
        """The index lines and acks of the jobs stored in flush `seq`, once
        it has landed: also of one stored after (a testbed run whose result
        was held while its out dir came, exchange)."""
        if seq not in host.landed:
            return
        rec = host.landed[seq]
        # The record is also the job's first row (`rows`), which a verify
        # copy is compared with: copied, not taken apart.
        for path, r in host.unlanded.pop(seq, []):
            head = {k: v for k, v in r.items() if k != "row"}
            self.pending_rows.setdefault(path, []).append({**head, "reads": (rec or {}).get("reads"), "row": r["row"]})
        for wid, s in list(host.stored.items()):
            if s == seq:
                host.acks.append(wid)
                del host.stored[wid]

    def flush_landed(self, host: Host, seq: int) -> dict | None:
        """Flush `seq` of `host`'s manifest, if it's where it goes (written
        after its tables): one GET."""
        use = S3Use()
        found = manifest_at(self.data_of(host, seq), self.args.s3_region, use)
        self.s3_count(tier2=use.tier2, down=use.down)
        return found

    def recover(self, host: Host) -> None:
        """A lost instance's flushes not seen to land: those whose manifest
        is in place land, the others' jobs are queued again (their rows came
        back, but their data is gone). A landed flush whose POSTs its worker
        didn't get to tell counts them from its manifest: a file each, sent
        once."""
        if not host.unlanded:
            return
        seqs = sorted(host.unlanded)
        with cf.ThreadPoolExecutor(max_workers=len(seqs)) as ex:
            found = dict(zip(seqs, ex.map(lambda s: self.flush_landed(host, s), seqs)))
        for seq in seqs:
            if found[seq] is not None:
                self.land(host, seq, None)
                if str(seq) not in host.s3_flushes and not self.local:
                    size = sum(t["bytes"] for t in found[seq]["tables"].values())
                    host.s3_flushes[str(seq)] = {"posts": len(found[seq]["tables"]) + 1, "sent": size, "stored": size}
        self.count_host(host)
        back = []
        for wid, seq in list(host.stored.items()):
            del host.stored[wid]
            item = self.items.get(wid)
            if item is not None:
                self.done.discard(wid)
                back.append(item)
                if item.job.kind == "testbed":
                    # Real time: its run again is a run of its own.
                    self.rows.pop(item.job.id, None)
        host.unlanded.clear()
        self.queue.extendleft(reversed(back))
        log(f"{host.id}: {sum(m is not None for m in found.values())} of its {len(seqs)} flushes not seen to "
            "land were in place" + (f"; {len(back)} jobs whose data was lost queued again" if back else ""))

    def count_host(self, host: Host) -> None:
        """An instance's own S3 use, its POSTs by flush (its worker's count,
        sync's `s3`), as a running total in the ledger when it has grown."""
        use = S3Use(self.args.s3_region or "")
        for f in host.s3_flushes.values():
            use.tier1["post"] += f["posts"]
            use.up[host.region] += f["sent"]
            use.stored += f["stored"]
        key = (sum(use.tier1.values()), sum(use.up.values()), use.stored)
        if use and key != host.s3_counted:
            host.s3_counted = key
            s3_record(self.name, "host", use, host.id)

    def s3_count(self, tier1: dict | None = None, tier2: dict | None = None, up: dict | None = None,
                 down: dict | None = None) -> None:
        """Counts the controller's S3 requests and bytes (from any thread)."""
        with self.s3_lock:
            for a, b in ((self.s3_use.tier1, tier1), (self.s3_use.tier2, tier2), (self.s3_use.up, up),
                         (self.s3_use.down, down)):
                a.update({k: v for k, v in (b or {}).items() if v})

    def flush_s3(self) -> None:
        """The controller's S3 requests since the last, a line of the
        ledger."""
        with self.s3_lock:
            use, self.s3_use = self.s3_use, S3Use(self.args.s3_region or "")
        if use:
            s3_record(self.name, "controller", use)

    def fail(self, host: Host, item: Item, res: dict) -> None:
        self.attempts[item.wid] += 1
        tail = (res.get("log_tail") or "").splitlines()[-3:]
        log(f"job {item.wid} failed on {host.id}: {res.get('error')}" + "".join(f"\n    {t}" for t in tail))
        if self.attempts[item.wid] < 2:
            self.queue.appendleft(item)
        else:
            self.give_up(host.id, item, res)

    def give_up(self, host: str | None, item: Item, res: dict) -> None:
        """Records the item as failed for good, and so the items that wait
        on its job if that job is done without a row."""
        self.done.add(item.wid)
        self.failed += 1
        for m, j in self.owners[item.job.id]:
            append_jsonl(m.state / "failures.jsonl", [{
                "id": j.id, "arm": j.arm, "env": self.env_of(j), "host": host, **res,
            }])
        jid = item.job.id
        if jid in self.waiting and jid not in self.rows and all(
            i.wid in self.done for i in self.items.values() if i.job.id == jid and i.copy != "canary"
        ):
            for w in self.waiting.pop(jid):
                log(f"job {w.wid} waited on {jid}, which failed")
                self.give_up(None, w, {"error": f"waited on {jid}, which failed"})

    def requeue(self, host: Host) -> None:
        back = [i for i in host.assigned.values() if i.wid not in self.done and i.copy != "canary"]
        self.queue.extendleft(reversed(back))
        host.assigned.clear()

    def lose(self, host: Host, why: str, terminate_it: bool = True) -> None:
        self.take_fetched(host)
        if host.deadline is not None:
            why += f"; {host.drained} jobs ran while it drained"
        log(f"lost {host.id} ({host.type} in {host.zone}): {why}; {len(host.assigned)} jobs requeued")
        self.recover(host)
        self.requeue(host)
        self.end_host(host)
        if self.local:
            self.replace_local()
        if terminate_it and not self.local:
            try:
                terminate(host.region, [host.id])
            except AwsError as e:
                log(f"terminating {host.id}: {e}")

    def take_fetched(self, host: Host) -> None:
        """Takes `host`'s held runs (Host.held) whose out dirs have come
        since its last sync, as a sync would have (take_done), before it
        goes (lose; a wind-down's end, wind_down): its last sync may have
        come before them, and end_host would remove them, running them
        again. One still on its way, or whose fetch failed, isn't waited
        for: it runs again."""
        with self.fetch_lock:
            here = [res for wid, res in host.held.items()
                    if self.staged(host, self.items[wid]).is_dir()]
        for res in here:
            del host.held[res["id"]]
            self.take_done(host, res)

    def end_host(self, host: Host) -> None:
        """Marks `host` lost: its fetches queued never start, one under way
        ends without putting its dir in place (fetch), and the dirs fetched
        but not stored go. Its runs held for them run again (requeue): lose
        takes those whose dirs came first (take_fetched)."""
        with self.fetch_lock:
            host.state, host.ended = "lost", time.time()
            for key in [k for k in self.fetching if k[0] == host.id]:
                self.fetching.pop(key).cancel()
            for key in [k for k in self.fetch_failed if k[0] == host.id]:
                del self.fetch_failed[key]
        self.sweep_staged(self.ms, lambda hid, partial: hid == host.id and not partial)

    def sweep_staged(self, ms: list[Matrix], gone) -> None:
        """Removes what fetches left in the testbed matrices of `ms`'s runs/
        that `gone(host id, partial)` says should go: a host's fetched out
        dir (runs/.<id>.<host>) or, partial, one cut short (its .tmp and
        .tar.gz). A fetch under way removes its own partials as it ends."""
        for m in ms:
            if m.kind != "testbed" or not (m.state / "runs").is_dir():
                continue
            for p in (m.state / "runs").glob(".*"):
                name = p.name[1:]
                partial = name.endswith((".tmp", ".tar.gz"))
                name = name.removesuffix(".tmp").removesuffix(".tar.gz")
                jid, _, hid = name.partition(".")
                if not jid or not hid or not gone(hid, partial):
                    continue
                if p.is_dir():
                    shutil.rmtree(p, ignore_errors=True)
                else:
                    p.unlink(missing_ok=True)

    def sweep_fetches(self) -> None:
        """At setup: what earlier controllers' fetches left that's no host's
        of this run, a run's out dir no controller stored (its host gone)
        and every fetch cut short. A kept host (--keep) reports its unacked
        runs again, and the dirs fetched from it are taken as they are. A
        matrix that another live run includes is left alone."""
        others = [r for r in live_runs() if r.name != self.name]
        mine = {h.id for h in self.hosts}
        ms = [m for m in self.ms if not any(m.name in r.matrices for r in others)]
        try:
            self.sweep_staged(ms, lambda hid, partial: partial or hid not in mine)
        except OSError as e:
            log(f"clearing what earlier fetches left: {e}")

    # -- dispatch

    def take(self, host: Host) -> list[Item]:
        if host.state != "ready":
            return []
        # A draining instance (interrupted, at its --hours end, its store
        # broken) takes nothing: its worker starts nothing more.
        if host.deadline is not None:
            return []
        others = sum(1 for h in self.hosts if h is not host and h.state != "lost")
        if self.testbed is not None:
            return self.take_group(host, others)
        # Its free slots, then jobs queued behind the running ones, which a
        # sync's worth couldn't keep busy: up to prefetch_s of work per slot
        # (a running job counts half, as in work_left), and no more work
        # than its capacity's share of what's left. A long job queued
        # behind others starts late, so one at the head stops it once the
        # run has less than twice its length left: it could end the run
        # late.
        ready = sum(h.capacity for h in self.hosts if h.state == "ready")
        prefetch = self.prefetch_s()
        remaining = self.work_left() / max(ready, 1)
        goal = min(host.capacity * prefetch, remaining * host.capacity)
        have = sum(
            self.expected(i) * (0.5 if i.wid in host.running else 1)
            for i in host.assigned.values() if i.copy != "canary"
        )
        out, skipped = [], []
        while self.queue and (len(host.assigned) < host.slots or have < goal):
            item = self.queue.popleft()
            if item.wid in self.done or item.wid in host.assigned:
                continue
            if host.id in self.took[item.job.id] and others:
                skipped.append(item)
                continue
            long = self.expected(item) / host.speed
            if len(host.assigned) >= host.slots and long > prefetch and remaining < 2 * long:
                self.queue.appendleft(item)
                break
            out.append(item)
            host.assigned[item.wid] = item
            self.took[item.job.id].add(host.id)
            have += self.expected(item)
        self.queue.extendleft(reversed(skipped))
        return out

    def take_group(self, host: Host, others: int) -> list[Item]:
        """A testbed host's next group, whole, once it has nothing left: the
        first queued group none of whose jobs it took, while there are other
        hosts to take those."""
        if host.assigned:
            return []
        self.queue = collections.deque(i for i in self.queue if i.wid not in self.done)
        for g in dict.fromkeys(i.job.group for i in self.queue):
            items = [i for i in self.queue if i.job.group == g]
            if others and any(host.id in self.took[i.job.id] for i in items):
                continue
            self.queue = collections.deque(i for i in self.queue if i.job.group != g)
            for k, item in enumerate(items):
                host.assigned[item.wid] = item
                self.took[item.job.id].add(host.id)
                self.order[item.wid] = k
                self.seqs[item.wid] = len(self.seqs) + 1
            return items
        return []

    def exchange(self, host: Host, jobs: list[Item], acks: list[str], flush_acks: list[int] = (),
                 flush: bool = False, wind_down: float | None = None) -> dict:
        """A sync, then the testbed runs it reports done whose out dirs are
        here (fetched): one not here yet is held back from absorb, its host
        keeping it, until a later sync."""
        reply = self.sync(host, jobs, acks, flush_acks, flush, wind_down)
        if self.testbed is not None:
            done = []
            for res in reply["done"]:
                if self.fetched(host, res):
                    done.append(res)
                else:
                    reply.setdefault("held", []).append(res)
            reply["done"] = done
        return reply

    def fetched(self, host: Host, res: dict) -> bool:
        """Whether a finished testbed run's out dir is here, fetched from
        its host (staged), else its fetch is started (on self.fetcher, whose
        success wakes the loop) or under way: the sync that reports the run
        doesn't wait for it. A failed fetch starts again at a sync
        FETCH_RETRY_S after the one that found it failed, and one that
        finds FETCH_TRIES failures fails the run (its row dropped, `error`
        saying why: it runs again, as a failed run does). A stored run, its
        flush not landed, is here already, and one with nothing to fetch
        (no row, or not the run's, or done already: a duplicate run's
        reported again for its flush, or a run that finished elsewhere
        first) needs nothing."""
        item = self.items.get(res["id"])
        if res.get("row") is None or item is None or res["id"] in host.stored or res["id"] in self.done:
            return True
        staged = self.staged(host, item)
        key = (host.id, res["id"])
        now = time.time()
        with self.fetch_lock:
            if host.state == "lost":
                return False
            fut = self.fetching.get(key)
            if fut is not None and not fut.done():
                return False
            if fut is not None:
                del self.fetching[key]
                why = fetch_error(fut)
                if why is not None:
                    n = self.fetch_failed.get(key, (0, 0.0, ""))[0]
                    self.fetch_failed[key] = (n + 1, now, why)
            if staged.is_dir():
                self.fetch_failed.pop(key, None)
                return True
            n, at, why = self.fetch_failed.get(key, (0, 0.0, ""))
            if n >= FETCH_TRIES:
                del self.fetch_failed[key]
                res["row"] = None
                res["error"] = f"its out dir didn't come from {host.id} in {n} tries: {why}"
                return True
            if now - at < FETCH_RETRY_S:
                return False
            fut = self.fetcher.submit(self.fetch, host, res, staged)
            self.fetching[key] = fut
        fut.add_done_callback(lambda f: fetch_error(f) is None and self.wake.set())
        return False

    def staged(self, host: Host, item: Item) -> Path:
        """Where a finished testbed run's out dir comes from `host`: beside
        its place, the first owner's runs/<id>, as runs/.<id>.<host> (its
        tar and extraction beside that), which store_testbed moves into
        place once it takes the run. A fetch that ends after its host is
        lost (a spot notice's, a wind-down's) so puts nothing where its
        rerun's goes."""
        jid = item.job.id
        return self.owners[jid][0][0].state / "runs" / f".{jid}.{host.id}"

    def unstage(self, host: Host, item: Item) -> None:
        """Drops what `host` fetched of a run done already (absorb's ack of
        it): its staged dir, and its fetch and failures. A fetch of it under
        way puts nothing there (fetch)."""
        key = (host.id, item.wid)
        with self.fetch_lock:
            fut = self.fetching.pop(key, None)
            if fut is not None:
                fut.cancel()
            self.fetch_failed.pop(key, None)
            self.fetch_of.pop(key, None)
        shutil.rmtree(self.staged(host, item), ignore_errors=True)

    def fetch(self, host: Host, res: dict, staged: Path) -> str | None:
        """Brings a finished testbed run's out dir here, extracted as this
        user, as `staged` (staged): None once it's there, else why not. One
        whose host was lost before it started (end_host) fetches nothing,
        one whose host was lost meanwhile isn't put there, and one whose
        run is done meanwhile (on another host) neither. A tarball that came
        whole counts in fetch_spans, its bytes having crossed whatever
        follows, and its bytes and transfer's seconds go to fetch_of for
        its row."""
        with self.fetch_lock:
            if host.state == "lost":
                return "its host is lost"
        tmp = staged.with_name(staged.name + ".tmp")
        tar = staged.with_name(staged.name + ".tar.gz")
        try:
            staged.parent.mkdir(parents=True, exist_ok=True)
            t0 = time.time()
            if self.local:
                shutil.copyfile(host.dir / "done" / f"{res['id']}.tar.gz", tar)
            else:
                self.ssh.get(host, f"farm/done/{res['id']}.tar.gz", tar)
            t1, size = time.time(), tar.stat().st_size
            with self.fetch_lock:
                self.fetch_spans.append((t0, t1, size))
                self.fetch_of[(host.id, res["id"])] = (size, t1 - t0)
            shutil.rmtree(tmp, ignore_errors=True)
            with tarfile.open(tar) as t:
                t.extractall(tmp, filter="data")
            with self.fetch_lock:
                if host.state == "lost":
                    return "its host is lost"
                if res["id"] in self.done:
                    return "its run is done"
                os.replace(tmp / "out", staged)
            return None
        except Exception as e:
            log(f"fetching job {res['id']}'s run from {host.id}: {e}")
            return str(e) or type(e).__name__
        finally:
            tar.unlink(missing_ok=True)
            shutil.rmtree(tmp, ignore_errors=True)

    def sync(self, host: Host, jobs: list[Item], acks: list[str], flush_acks: list[int] = (),
             flush: bool = False, wind_down: float | None = None) -> dict:
        drop = list(host.drop)
        req = json.dumps({"ack": acks, "jobs": [self.wire(i, host) for i in jobs], "drop": drop,
                          "ack_flushes": list(flush_acks), "flush": flush, "wind_down": wind_down})
        if self.local:
            p = subprocess.run(
                [sys.executable, str(HERE / "worker.py"), "sync", "--dir", str(host.dir)],
                input=req, capture_output=True, text=True, timeout=60,
            )
        else:
            p = self.ssh.run(host, "python3 farm/worker.py sync", input=req, timeout=60)
        if p.returncode:
            raise RuntimeError(p.stderr.strip() or f"exit {p.returncode}")
        reply = json.loads(p.stdout)
        host.drop = [w for w in host.drop if w not in drop]
        return reply

    def take_done(self, host: Host, res: dict) -> None:
        """A finished job `res` its host reports (absorb; a held run's
        whose out dir came since, take_fetched): stored, failed, or
        acked as nothing more."""
        wid = res["id"]
        # A stored job's result is acked once its flush lands (land).
        if wid in host.stored:
            return
        item = host.assigned.pop(wid, None)
        if item is None:
            item = self.items.get(wid)
            if item is None or wid in self.done:
                host.acks.append(wid)
                if item is not None and self.testbed is not None:
                    self.unstage(host, item)
                return
        if item.copy == "canary":
            host.acks.append(wid)
            return  # the boot's, whose ack didn't arrive
        if res.get("requeue"):
            # Killed for an interruption or the host's end: no attempt
            # spent, and back to the queue unless given back already.
            host.acks.append(wid)
            if wid not in host.given and item not in self.queue:
                self.queue.appendleft(item)
            host.given.discard(wid)
            return
        host.busy_s += res.get("wall_s") or 0
        if res.get("row") is not None:
            if host.deadline is not None:
                host.drained += 1
            self.store(host, item, res)
            if res.get("flush") is None:
                host.acks.append(wid)
        else:
            host.acks.append(wid)
            self.fail(host, item, res)

    def absorb(self, host: Host, reply: dict) -> None:
        for res in reply["done"]:
            self.take_done(host, res)
        for f in reply.get("flushes", []):
            self.land(host, f["seq"], f)
        if reply.get("s3"):
            host.s3_flushes.update(reply["s3"].get("flushes", {}))
            self.count_host(host)
        st = reply.get("store") or {}
        if st.get("error") != host.store_error:
            if st.get("error"):
                log(f"{host.id}: its store: {st['error'].strip().splitlines()[-1]}")
            host.store_error = st.get("error")
        # Its store can't fold (its folds kept failing, or a thread of it
        # died). Its worker gives its jobs back, writes `ending` and ends its
        # host once its results are taken and its flushes are up: the host
        # drains until then (below), and is lost (terminated) at its
        # deadline, BROKEN_WAIT_S at most, should it not end itself.
        broke = bool(st.get("broken")) and host.state != "lost" and host.broken is None
        if broke:
            host.broken = st["broken"].strip().splitlines()[-1]
        host.running = set(reply["running"])
        host.held = {res["id"]: res for res in reply.get("held", [])}
        there = set(reply["queued"]) | set(reply["running"]) | set(reply.get("folding", [])) | set(host.held)
        note = reply.get("note")
        if note != host.note:
            if note:
                log(f"{host.id}: {note}")
            host.note = note
        for wid in there - set(host.assigned) - host.given:
            item = self.items.get(wid)
            if item is not None and wid not in self.done:
                host.assigned[wid] = item
                self.took[item.job.id].add(host.id)
                try:
                    self.queue.remove(item)
                except ValueError:
                    pass
                waits = self.waiting.get(self.waits_on(item.job), [])
                if item in waits:
                    waits.remove(item)
                    if not waits:
                        del self.waiting[self.waits_on(item.job)]
        gone = [host.assigned.pop(w) for w in list(host.assigned) if w not in there]
        back = [i for i in gone if i.copy != "canary" and i.wid not in self.done]
        if back:
            log(f"{host.id} lost track of {len(back)} jobs; requeued")
            self.queue.extendleft(reversed(back))
        deadline = reply.get("interrupting")
        ending = reply.get("ending")
        now = time.time()
        notice = bool(deadline) and host.interrupted is None
        if notice:
            # A pool AWS takes instances back from is one to stay out of,
            # and the instance is AWS's to reclaim (RECLAIM_GRACE); one of
            # test jobs drains until then, or until it ends sooner (its
            # store broke). Recorded whether or not it drains already.
            if not self.local:
                self.backoff[(host.type, host.zone)] = now + POOL_BACKOFF
            host.interrupted = now
            at = deadline if isinstance(deadline, float) else now + 120
            host.deadline = at if host.deadline is None else min(host.deadline, at)
            skip = f"skipping {host.type} in {host.zone} for {POOL_BACKOFF // 60} min"
            # A testbed host's running run can't end in time: it's lost at
            # once, unless it holds finished runs (their out dirs on their
            # way, held, or their tables' flush not landed), for which it
            # drains until the notice's time.
            if self.testbed is not None and not host.held and not host.stored:
                self.lose(host, f"spot interruption notice; left for AWS to reclaim, and {skip}",
                          terminate_it=False)
                return
        if broke:
            limit = now + BROKEN_WAIT_S
            host.deadline = min(x for x in (host.deadline, float(ending) if ending else None, limit) if x is not None)
            back = self.give_back(host, reply.get("started", {}), now)
            log(f"{host.id}: its store is broken ({host.broken}): draining until its worker ends it, within "
                f"{host.deadline - now:.0f} s, {back} jobs given back"
                + (f"; a spot interruption notice too, {skip}" if notice else ""))
        elif notice and self.testbed is not None:
            back = self.give_back(host, reply.get("started", {}), now)
            log(f"{host.id} ({host.type} in {host.zone}): spot interruption notice; {len(host.held)} finished runs "
                f"to fetch and {len(host.stored)} to land within {host.deadline - now:.0f} s, {back} jobs given "
                f"back; {skip}")
        elif notice:
            back = self.give_back(host, reply.get("started", {}), now)
            log(f"{host.id} ({host.type} in {host.zone}): spot interruption notice; it flushes "
                f"within {host.deadline - now:.0f} s, {back} jobs given back, {len(host.assigned)} kept "
                f"to end within {NOTICE_FINISH_S} s, {len(host.stored)} jobs' data still to land; {skip}")
        elif ending and not deadline and host.deadline is None:
            # Its --hours end: drained as an interrupted one is, until its
            # shutdown.
            host.deadline = ending
            back = self.give_back(host, reply.get("started", {}), now)
            log(f"{host.id} ({host.type} in {host.zone}): its --hours end; it flushes and shuts down within "
                f"{host.deadline - now:.0f} s, {back} jobs given back")
        elif host.broken is not None and not reply.get("serving") and not host.assigned and not host.stored:
            # Its worker has ended itself, and it holds nothing.
            self.lose(host, f"its store is broken ({host.broken}) and its worker has ended",
                      terminate_it=not host.ends_itself())
        elif (self.testbed is not None and host.interrupted is not None and not host.held and not host.stored
              and not any(i.copy != "canary" for i in host.assigned.values())):
            self.lose(host, "spot interruption notice; its finished runs are in, and it's left for AWS to reclaim",
                      terminate_it=False)
        elif host.deadline is not None and host.state == "ready":
            back = self.give_back(host, reply.get("started", {}), time.time())
            if back:
                log(f"{host.id}: draining, {back} more jobs given back")
        elif not reply.get("serving") and host.assigned:
            log(f"{host.id}: the worker isn't running; restarting it")
            if self.local:
                self.start_local(host)
            else:
                self.pool.submit(self.start_worker, host)

    def give_back(self, host: Host, started: dict[str, float], now: float) -> int:
        """A draining instance's jobs (interrupted, at its --hours end, its
        store broken; a testbed one's on its store's break), back to the
        head of the queue, but the running ones expected to end within
        NOTICE_FINISH_S: queued ones to be dropped from its queue at the
        next sync, running ones left to its worker, which kills them. Each
        is the host's given (Host.given): its worker may still list it
        (one that ended into a broken store's fold/, one queued until the
        drop lands), which the reconciling doesn't take back, and its
        `requeue` result, which a broken store's worker sends for its
        queued and folding ones too, doesn't queue it again (a row one
        still sends is a copy's). A testbed run held for its out dir
        (Host.held) has finished: it stays, to be stored once it's here."""
        back = []
        for wid, item in list(host.assigned.items()):
            if item.copy == "canary" or wid in host.held:
                continue
            if wid in started:
                if self.expected(item) / host.speed - (now - started[wid]) <= NOTICE_FINISH_S:
                    continue
            else:
                host.drop.append(wid)
            host.given.add(wid)
            back.append(host.assigned.pop(wid))
        self.queue.extendleft(reversed(back))
        return len(back)

    def wind_down(self, why: str) -> None:
        """The run stops short (`why`: an exception, a signal): before its
        instances go, each that holds data or runs jobs takes its queued
        jobs back, kills those running that can't end in time and flushes
        what it holds, as on an interruption notice but by WIND_DOWN_S from
        now (or its own notice's time, if sooner). Its syncs, a DRAIN_TICK
        apart, take what ends and land what lands (index lines written)
        until nothing is left or that time; testbed runs whose out dirs came
        after the last are taken then (take_fetched), a flush not seen to
        land is looked for in S3 (recover), and what isn't there is lost
        with its instance."""
        live = [h for h in self.hosts
                if h.state == "ready" and (h.stored or any(i.copy != "canary" for i in h.assigned.values()))]
        if not live:
            return
        until = time.time() + WIND_DOWN_S
        for h in live:
            h.wind_down = min(until, h.deadline) if h.deadline is not None else until
            for wid in [w for w in h.assigned if w not in h.running and w not in h.held]:
                h.drop.append(wid)
                h.assigned.pop(wid)
        log(f"{why}: {len(live)} instances flush what they hold within {WIND_DOWN_S} s: "
            f"{sum(len(h.stored) for h in live)} jobs' data not landed, "
            f"{sum(len(h.assigned) for h in live)} jobs running")
        while True:
            now = time.time()
            left = [h for h in live if h.state == "ready" and (h.stored or h.assigned) and now < h.wind_down]
            if not left:
                break
            batches = {h.id: (list(h.acks), list(h.flush_acks)) for h in left}
            futs = {h.id: self.pool.submit(self.exchange, h, [], *batches[h.id], False, h.wind_down) for h in left}
            for h in left:
                try:
                    reply = futs[h.id].result()
                    sent, sent_flushes = batches[h.id]
                    h.acks = h.acks[len(sent):]
                    h.flush_acks = h.flush_acks[len(sent_flushes):]
                    self.absorb(h, reply)
                except Exception as e:
                    log(f"{h.id}: winding down: {e!r}")
            self.flush_rows()
            self.flush_s3()
            time.sleep(max(0.0, (2 if self.local else DRAIN_TICK) - (time.time() - now)))
        for h in live:
            if h.state == "ready":
                self.take_fetched(h)
        held = sum(len(h.stored) for h in live if h.state == "ready")
        for h in live:
            if h.state == "ready" and h.unlanded:
                self.recover(h)
        self.flush_rows()
        log("wound down" + (f"; {held} jobs' data wasn't seen to land in time (looked for in S3 above)"
                            if held else ": every stored job's data landed"))

    def close_journals(self) -> None:
        """Its matrices' journals (PENDING) without the run's lines, once its
        instances are gone: what landed is indexed, and the rest went with
        them. A kept instance's (--keep) stay for the next run."""
        mine = f"farm/{self.name}/"
        for m in self.ms:
            if m.kind == "test":
                path = m.state / PENDING
                write_jsonl(path, [r for r in read_jsonl(path) if not str(r.get("src", "")).startswith(mine)])

    def drained(self, now: float) -> None:
        """Draining instances whose deadline has passed, what they hold back
        to the queue and their flushes not seen to land checked in S3
        (recover): an interrupted one or one at its --hours end left for
        AWS (Host.ends_itself), one whose store broke terminated."""
        for h in self.hosts:
            if h.state == "ready" and h.deadline is not None and now >= h.deadline:
                if not h.ends_itself():
                    self.lose(h, f"its store is broken ({h.broken}) and its drain is over")
                    continue
                self.lose(h, "its interruption is due; left for AWS to reclaim" if h.interrupted is not None
                          else "its --hours end is due", terminate_it=False)

    # -- the canary

    def local_canary(self) -> str:
        job = self.ms[0].canary_job()
        path = self.state / "canary.json"
        if path.exists():
            saved = json.loads(path.read_text())
            if saved.get("id") == job.id:
                return saved["trace"]
        log(f"running the canary here ({job.arm}, {dict(job.env)})")
        work = self.state / "canary"
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        cmd, env = worker.test_run(BIN / job.bin, job.test, dict(job.env), str(work))
        p = subprocess.run(cmd, cwd=work, env=env, capture_output=True, text=True)
        rows = [l[l.index("ROW {") + 4 :] for l in p.stdout.splitlines() if "ROW {" in l]
        if p.returncode or len(rows) != 1:
            sys.exit(f"the canary failed here:\n{p.stdout[-2000:]}\n{p.stderr[-2000:]}")
        trace = json.loads(rows[0])["trace"]
        path.write_text(json.dumps({"id": job.id, "trace": trace}))
        shutil.rmtree(work, ignore_errors=True)
        return trace

    def check_canary(self, host: Host, res: dict) -> None:
        trace = (res.get("row") or {}).get("trace")
        if trace == self.canary_trace:
            host.state = "ready"
            log(f"{host.id} ({host.type} in {host.zone}) passed the canary; {host.slots} slots; "
                f"{host.steps()}")
            return
        why = res.get("error") or f"trace {trace}, here {self.canary_trace}"
        log(f"CANARY FAILED on {host.id} ({host.type}): {why}\n{res.get('log_tail', '')}")
        raise SystemExit("the binaries don't reproduce on the instances; stopping")

    # -- instances

    def store_args(self, host: Host, home: Path, end_at: float | None) -> list[str]:
        """serve's store options for a host of test jobs whose farm dir is
        `home` (its policy file and binaries there)."""
        if not self.stores:
            return []
        out = ["--run", self.name, "--instance", host.id, "--policy", str(home / "policy.json"),
               "--rotate-mb", str(self.args.rotate_mb), "--duckdb", str(home / "bin" / self.duckdb)]
        if end_at is not None:
            out += ["--end-at", f"{end_at:.0f}"]
        return out

    def policies(self, host: Host) -> dict:
        """The presigned POST policies for `host`'s flushes (s3sign.py), each
        good for its --hours and half an hour more."""
        expires = datetime.datetime.fromtimestamp(host.launched + self.args.hours * 3600 + 1800, datetime.UTC)
        creds = worker.s3sign().credentials()
        return {
            name: worker.s3sign().policy(self.args.s3_bucket, self.args.s3_region,
                                         f"{prefix}/{self.name}/{host.id}/", expires, creds)
            for name, prefix in (("data", "sim-data"), ("samples", "sim-samples"))
        }

    def start_worker(self, host: Host) -> None:
        # Its --hours end, 10 minutes before the shutdown user-data
        # schedules: time to flush.
        end_at = host.launched + self.args.hours * 3600 - 600
        store = " ".join(shlex.quote(a) for a in self.store_args(host, Path("/home/ubuntu/farm"), end_at))
        cmd = (
            "sudo systemctl reset-failed sim-farm-worker 2>/dev/null; "
            "systemctl is-active --quiet sim-farm-worker || "
            "sudo systemd-run --unit sim-farm-worker --uid ubuntu --gid ubuntu "
            + ("-p SupplementaryGroups=docker " if self.testbed is not None else "")
            + "--working-directory /home/ubuntu/farm "
            f"python3 /home/ubuntu/farm/worker.py serve --slots {host.slots} "
            f"--job-timeout {self.args.job_timeout} --idle-minutes {self.args.idle_minutes} "
            f"--min-free-mb {int(self.slot_mem_gib * 1024)} --imds --poweroff {store}"
        )
        p = self.ssh.run(host, cmd)
        if p.returncode:
            raise RuntimeError(f"starting the worker: {p.stderr.strip()}")

    def start_boot(self, host: Host) -> None:
        host.boot = self.booter.submit(self.bootstrap, host)
        host.boot.add_done_callback(lambda _: self.wake.set())

    def booting(self, host: Host) -> None:
        if self.stopping.is_set():
            raise RuntimeError("stopping")
        if host.state == "lost":
            raise RuntimeError("lost")

    def bootstrap(self, host: Host) -> dict | None:
        """An instance's boot, on a thread of its own from its launch: its
        address once it's running, SSH, the worker and the binaries, the
        worker started, and for a new instance of test jobs the canary, whose
        result it returns (check_canary). None of it waits for a tick."""
        start = time.time()
        while host.ip is None:
            self.booting(host)
            try:
                got = aws(host.region, "ec2", "describe-instances", "--instance-ids", host.id)
                inst = got["Reservations"][0]["Instances"][0]
                st = inst["State"]["Name"]
                if st not in ("pending", "running"):
                    raise RuntimeError(f"it's {st}")
                if st == "running" and inst.get("PublicIpAddress"):
                    host.ip, host.running_at = inst["PublicIpAddress"], time.time()
                    break
            except AwsError as e:
                if e.code != "InvalidInstanceID.NotFound":  # not listed yet
                    raise
            if time.time() - start > BOOT_TIMEOUT_S:
                raise RuntimeError(f"not running after {BOOT_TIMEOUT_S / 60:g} minutes")
            time.sleep(2)
        denied = None
        while True:
            self.booting(host)
            try:
                # The boot leaves farm/bin last, or a failed setup's log.
                p = self.ssh.run(
                    host, "if [ -e farm/host-failed ]; then tail -n 20 farm/host-failed; exit 3; fi; "
                    "test -d farm/bin", timeout=30,
                )
                if p.returncode == 0:
                    break
                if p.returncode == 3:
                    raise RuntimeError("its setup failed:\n" + p.stdout.rstrip())
                why = p.stderr.strip()
            except subprocess.TimeoutExpired:
                why = "timeout"
            # Refused keys outlast the boot: a passphrase without an agent.
            if "Permission denied" in why:
                denied = denied or time.time()
                if time.time() - denied > 120:
                    raise SystemExit(
                        f"SSH refuses {self.ssh.key}: {why}\n"
                        "a key with a passphrase needs ssh-agent (eval $(ssh-agent); ssh-add KEY)"
                    )
            else:
                denied = None
            if time.time() - start > BOOT_TIMEOUT_S:
                raise RuntimeError(f"no SSH after {BOOT_TIMEOUT_S / 60:g} minutes: {why}")
            time.sleep(2)
        host.ssh_at = time.time()
        self.ssh.master(host)
        files = HOST_FILES
        if self.stores:
            policy = self.state / "policies" / f"{host.id}.json"
            policy.parent.mkdir(parents=True, exist_ok=True)
            policy.write_text(json.dumps(self.policies(host)))
            try:
                self.ssh.put(host, [policy], "farm/policy.json")
            finally:
                policy.unlink(missing_ok=True)
        self.ssh.put(host, files, "farm/")
        self.put_bins(host)
        self.start_worker(host)
        host.up_at = time.time()
        res = None
        if not host.adopted and self.testbed is None:
            res = self.run_canary(host)
        host.ready_at = time.time()
        return res

    def put_bins(self, host: Host) -> None:
        """The binaries onto the instance: from S3 when the run has them
        there, else (or if that fails) over SSH from here."""
        if self.s3_bins is not None:
            try:
                p = self.ssh.run(host, self.s3_bins.fetch(self.bins), timeout=300)
                # A presigned GET a binary (curl's retries uncounted), from
                # the bucket to the instance's region.
                self.s3_count(tier2={"bin_get": len(self.bins)},
                              down={host.region: sum((BIN / b).stat().st_size for b in self.bins)})
                if p.returncode == 0:
                    host.bins_at, host.bins_via = time.time(), "s3"
                    return
                why = (p.stderr or p.stdout).strip()[-300:]
            except (RuntimeError, subprocess.TimeoutExpired) as e:
                why = str(e)[-300:]
            log(f"{host.id}: binaries from S3 failed, copying them from here: {why}")
        self.ssh.put(host, [BIN / b for b in self.bins], "farm/bin/")
        host.bins_at, host.bins_via = time.time(), "scp"

    def run_canary(self, host: Host) -> dict:
        """The canary's result from the instance, polled a second apart (a
        sync that fails is tried again), and acked."""
        wid = self.canary_item.wid
        jobs = [self.canary_item]
        deadline = time.time() + self.args.job_timeout * 60 + 120
        failing = None
        while time.time() < deadline:
            self.booting(host)
            try:
                reply = self.sync(host, jobs, [])
            except Exception as e:
                # A sync that keeps failing fails the boot, rather than
                # hold the instance till the deadline.
                failing = failing or time.time()
                if time.time() - failing > SSH_GRACE:
                    raise RuntimeError(f"the canary's sync fails: {e}") from e
                time.sleep(1)
                continue
            failing = None
            jobs = []
            res = next((r for r in reply["done"] if r["id"] == wid), None)
            if res is not None:
                with contextlib.suppress(Exception):
                    self.sync(host, [], [wid])
                return res
            time.sleep(1)
        raise RuntimeError("the canary didn't finish")

    def refresh(self, now: float) -> None:
        """Each live host's state, from its region, for the ones that are
        gone (the boot finds the address), and whether AWS has reclaimed
        those it interrupted; a region that can't be listed this time leaves
        its hosts as they were."""
        waiting = [h for h in self.hosts if h.interrupted is not None and h.reclaimed is None]
        regions = sorted({h.region for h in self.hosts if h.state != "lost"} | {h.region for h in waiting})
        by_id, unlisted = {}, set()
        for r, got in in_regions(lambda r: farm_instances(r, self.name), regions).items():
            if isinstance(got, BaseException):
                log(f"{r}: listing the run's instances: {got}")
                unlisted.add(r)
            else:
                by_id.update((i["InstanceId"], i) for i in got)
        for h in waiting:
            if h.region in unlisted:
                continue
            inst = by_id.get(h.id)
            st = inst["State"]["Name"] if inst else "gone"
            if st not in ("pending", "running"):
                self.settle(h, end_reason(h.region, h.id, inst))
            elif now - h.interrupted > RECLAIM_GRACE:
                h.reclaimed, h.end_code = False, "terminated by the run"
                log(f"{h.id}: still running {RECLAIM_GRACE // 60} min after its interruption notice; "
                    "terminating it")
                try:
                    terminate(h.region, [h.id])
                except AwsError as e:
                    log(f"terminating {h.id}: {e}")
        for h in self.hosts:
            if h.state == "lost" or h.region in unlisted:
                continue
            inst = by_id.get(h.id)
            if inst is None and now - h.launched < 120:
                continue  # not listed yet
            st = inst["State"]["Name"] if inst else "gone"
            if st not in ("pending", "running"):
                reason = (inst or {}).get("StateReason", {})
                h.end_code = reason.get("Code")
                if h.end_code == SPOT_TERMINATION:
                    # Reclaimed as it drained, or before its worker told of
                    # the notice.
                    if h.interrupted is None:
                        log(f"{h.id}: AWS reclaimed it ({SPOT_TERMINATION}) before its worker told of the notice")
                    h.interrupted, h.reclaimed = h.interrupted or now, True
                self.lose(h, reason.get("Message", st), terminate_it=h.reclaimed is None)

    def settle(self, h: Host, code: str | None) -> None:
        """An interrupted instance has ended, as AWS tells: reclaimed (and
        unbilled in its first hour) if as a spot termination."""
        h.reclaimed, h.end_code = code == SPOT_TERMINATION, code
        log(f"{h.id}: AWS reclaimed it ({code})" if h.reclaimed
            else f"{h.id}: ended after its interruption notice ({code}), as AWS bills")

    def settle_interrupted(self) -> None:
        """At the run's end, how its interrupted instances not yet seen to
        end have ended, asked for by id; one still up is AWS's to reclaim
        within 2 minutes of its notice, and stays unsettled."""
        for h in self.hosts:
            if h.interrupted is None or h.reclaimed is not None:
                continue
            code = end_reason(h.region, h.id, None)
            if code is not None:
                self.settle(h, code)
            else:
                log(f"{h.id}: still up at the run's end, {time.time() - h.interrupted:.0f} s after "
                    "its interruption notice; AWS should reclaim it")

    def boots(self) -> None:
        """The instances whose boot has ended: ready (a new one of test jobs
        once its canary's trace is the one here), or lost, a launched one's
        pool skipped (boot_failed). An adopted one's boot counts for and
        against nothing: an earlier run launched it, and it boots with no
        setup. Those that passed come first, as having passed before. A
        launched one that booted slowly skips its pool (boot_slow)."""
        ended = [h for h in self.hosts
                 if h.state in ("booting", "adopting") and h.boot is not None and h.boot.done()]
        for h in sorted(ended, key=lambda h: h.boot.exception() is not None):
            try:
                res = h.boot.result()
            except Exception as e:
                why = f"bootstrap failed: {e}"
                self.lose(h, why if h.adopted else f"{why}; {self.boot_failed(h, str(e), time.time())}")
                continue
            if res is not None:
                self.check_canary(h, res)
            else:
                h.state = "ready"
                log(f"{h.id} ({h.type} in {h.zone}) is ready; {h.steps()}")
            if not h.adopted:
                self.boot_passed(h, time.time())
                if slow := self.boot_slow(h, time.time()):
                    log(f"{h.id}: {slow}")

    def boot_slow(self, h: Host, now: float) -> str | None:
        """Whether a launched instance's boot that passed was slow: over
        SLOW_BOOT times, and SLOW_BOOT_S over, the median boot of the run's
        other pools' instances, which boot as it does (the same binaries and
        canary); never while no other pool's boot has passed. A slow one
        skips its pool for POOL_BACKOFF (Run.slow), but for when no other
        pool fits (pick): a slow boot beats none; one there that isn't
        lifts it. It counts for nothing in the skips of failed boots: it
        passed. Says so, or None."""
        took, key = h.boot_s(), (h.type, h.zone)
        others = [b for o in self.hosts if (o.type, o.zone) != key and (b := o.boot_s()) is not None]
        if took is None or not others:
            return None
        typical = statistics.median(others)
        if took <= max(SLOW_BOOT * typical, typical + SLOW_BOOT_S):
            self.slow.pop(key, None)
            return None
        self.slow[key] = max(self.slow.get(key, 0.0), now + POOL_BACKOFF)
        return (f"its boot took {took:.0f} s, other pools' {typical:.0f} s (their median); skipping {h.type} in "
                f"{h.zone} for {span(POOL_BACKOFF)}, unless no other pool fits")

    def boot_failed(self, h: Host, why: str, now: float) -> str:
        """A launched instance's boot failed (`why`): it counts towards
        boots_held's failures since the last pass, and its pool is skipped,
        POOL_BACKOFF first; its zone too once boots of BOOT_SPREAD types
        failed there, its region once they failed in BOOT_SPREAD of its
        zones, and its type in every region once its failed in BOOT_SPREAD
        regions, each counting the failures of the last BOOT_WINDOW_S since
        one last passed there. A zone, region or type that holds every pool
        of the run (a run of one region, say) leaves no pool when skipped,
        as launches waiting do (boots_held), and so is skipped only on what
        makes them wait: failures there in BOOT_POOLS pools (every pool, if
        fewer), all of them since one of the run's boots last passed, as
        boots_held counts them: waves launched one a boot cycle apart fail
        their third pool past any window sized to two. Two unrelated bad
        pools there skip only themselves. A scope that fails again once its
        skip lapsed, none passing there between, is skipped twice as long
        as it last was; one failing while skipped, as it was. Says what it
        skips."""
        self.boot_since_pass.append(BootFail(now, h.type, h.zone, h.region))
        self.boot_why = why
        self.boot_fails = [f for f in self.boot_fails if f.at > now - BOOT_WINDOW_S]
        self.boot_fails.append(BootFail(now, h.type, h.zone, h.region))
        # Each scope's spread: the types failing in its zone, the zones in
        # its region, the regions of its type.
        spread, wide, unwindowed = {}, [], set()
        for scope, of in (("zone", "type"), ("region", "zone"), ("type", "region")):
            name = getattr(h, scope)
            every = all(getattr(p, scope) == name for p in self.pools)
            if every:
                # Every pass is the scope's.
                fails = [f for f in self.boot_since_pass if getattr(f, scope) == name]
                unwindowed.add(scope)
            else:
                passed = self.boot_passes.get((scope, name), float("-inf"))
                fails = [f for f in self.boot_fails if getattr(f, scope) == name and f.at > passed]
            spread[scope] = {getattr(f, of) for f in fails}
            if len(spread[scope]) >= BOOT_SPREAD and (
                    not every or len({(f.type, f.zone) for f in fails}) >= min(BOOT_POOLS, len(self.pools))):
                wide.append(scope)
        lengths = {}
        for key in [("pool", h.type, h.zone)] + [(s, getattr(h, s)) for s in wide]:
            prev = self.boot_skips.get(key)
            if prev is None or prev.at <= self.boot_passes.get(key, float("-inf")):
                prev, length = None, POOL_BACKOFF
            else:
                length = prev.length * 2 if prev.until <= now else prev.length
            self.boot_skips[key] = BootSkip(max(now + length, prev.until if prev else 0.0), now, length)
            lengths[key[0]] = length
        where = {"pool": f"{h.type} in {h.zone}", "zone": f"every pool of {h.zone}",
                 "region": f"every pool of {h.region}", "type": f"{h.type} in every region"}
        because = {"zone": f"boots of {len(spread['zone'])} types failed in {h.zone}",
                   "region": f"boots failed in {len(spread['region'])} zones of {h.region}",
                   "type": f"{h.type}'s failed in {len(spread['type'])} regions"}
        shown = [s for s in wide if not (s == "zone" and "region" in wide)] or ["pool"]
        within = {s: "" if s in unwindowed else f" within {span(BOOT_WINDOW_S)}" for s in wide}
        return ("skipping " + " and ".join(f"{where[s]} for {span(lengths[s])}" for s in shown)
                + (f" ({'; '.join(because[s] + within[s] for s in wide)}, with none passing since)"
                   if wide else ""))

    def boot_passed(self, h: Host, now: float) -> None:
        """A launched instance's boot passed: boots work, in its pool, its
        zone, its region and for its type. The failures since the last pass
        hold nothing more (boots_held), its zone's, region's and type's skips
        for failed boots go (its pool's own stays), and each of those scopes
        skips for POOL_BACKOFF first when its boots fail again."""
        self.boot_since_pass = []
        self.last_pass = now
        for key in (("pool", h.type, h.zone), ("zone", h.zone), ("region", h.region), ("type", h.type)):
            self.boot_passes[key] = now
            if key[0] != "pool":
                self.boot_skips.pop(key, None)

    def boot_skipped(self, p: Pool, now: float, since: float = float("-inf")) -> bool:
        """Whether failed boots skip the pool: its own, its zone's, its
        region's or its type's skip, set after `since`."""
        return any(
            (s := self.boot_skips.get(k)) is not None and s.until > now and s.at > since
            for k in (("pool", p.type, p.zone), ("zone", p.zone), ("region", p.region), ("type", p.type))
        )

    def boots_held(self, now: float) -> str | None:
        """Why launches wait (scale), or None: the failures since one of the
        run's boots last passed are in BOOT_POOLS pools or more, in
        BOOT_SPREAD regions and of BOOT_SPREAD types, which a bad pool, zone,
        region or type doesn't explain (their skips handle those); or they
        are in BOOT_POOLS pools (every pool, if the run has fewer) and skip
        every pool, as they can in a run of one region or one type. Pools,
        not boots: a bad pool fails every boot a wave launched in it, and two
        bad pools' own skips explain them, whatever wider ones they set."""
        fails = self.boot_since_pass
        pools = {(f.type, f.zone) for f in fails}
        regions, types = {f.region for f in fails}, {f.type for f in fails}
        if len(pools) >= BOOT_POOLS and len(regions) >= BOOT_SPREAD and len(types) >= BOOT_SPREAD:
            return (f"{len(fails)} boots failed in {len(pools)} pools since one last passed, in {len(regions)} "
                    f"regions and {len(types)} types")
        if (self.pools and len(pools) >= min(BOOT_POOLS, len(self.pools))
                and all(self.boot_skipped(p, now, self.last_pass) for p in self.pools)):
            return f"boots failed in {len(pools)} pools since one last passed, skipping all {len(self.pools)}"
        return None

    def read_budgets(self, now: float, launching: bool = True) -> list[tuple[Region, Pool, dict]]:
        """The budgets of the regions whose reading is due (only those
        holding lost launches' tokens, Region.lost, unless `launching`):
        each region's spot quota less what else counts against it there (or,
        if the quota can't be read, --max-region-vcpus or --max-vcpus), at
        most --max-region-vcpus. The describe that counts a region's spot
        instances finds its lost launches' too, by their client tokens: the
        instances found, each with its region and its launch's pool, are
        returned and their tokens dropped, as are those a reading begun
        LOST_LAUNCH_S or more after their failure missed."""
        due = [r for r in self.regions.values() if now >= r.next_budget and (launching or r.lost)]
        if not due:
            return []
        mine = {h.id for h in self.hosts if h.state != "lost"}
        asked = time.time()
        got = in_regions(lambda r: (spot_quota(r), spot_vcpus_outside(r, mine, self.regions[r].lost)),
                         [r.name for r in due])
        # From the reading, not the tick's start: a reading tried through an
        # outage takes minutes (aws_cli).
        read_at = time.time()
        cap = self.args.max_region_vcpus
        lost = []
        for r in due:
            r.next_budget = read_at + BUDGET_REFRESH
            res = got[r.name]
            if isinstance(res, BaseException):
                if r.budget is None:
                    sys.exit(f"{r.name}: reading the spot budget: {res}")
                log(f"{r.name}: reading the spot budget: {res}; it stays {r.budget} vCPUs")
                continue
            quota, (outside, found) = res
            for token, (pool, failed_at) in list(r.lost.items()):
                if token in found:
                    del r.lost[token]
                    lost.append((r, pool, found[token]))
                elif asked - failed_at >= LOST_LAUNCH_S:
                    del r.lost[token]
                    log(f"{r.name}: no instance of a lost launch's client token {LOST_LAUNCH_S // 60} min "
                        f"after it failed ({pool.type} in {pool.zone}); looking no more")
            if quota is not None:
                budget = quota - outside
            elif cap is not None or self.args.max_vcpus is not None:
                budget = cap if cap is not None else self.args.max_vcpus
            elif r.budget is None:
                sys.exit(f"{r.name}: can't read the spot vCPU quota; pass --max-vcpus or --max-region-vcpus")
            else:
                continue
            if cap is not None:
                budget = min(budget, cap)
            if budget != r.budget:
                log(f"{r.name}: budget {budget} vCPUs (quota {quota}, {outside} in other spot instances)")
            r.budget = budget
        return lost

    def take_lost(self, now: float, want: float, held: bool = False) -> float:
        """The instances of the run's lost launches that the due budget
        readings find (read_budgets, every due region's when `want` is
        positive, else only those holding tokens'): each pending or running
        one adopted while the run wants capacity (`want`, scale's deficit,
        counted as its launches are; none while launches are `held`) and has
        room for it as a launch would (cheapest: its region's room after
        the reading, which --max-vcpus and --max-region-vcpus bound, and
        its pool's share) in a pool failed boots don't skip (boot_skipped),
        as a launched one (Host.found), and the rest terminated, their
        vCPUs counting against the region's budget until its next reading,
        as a shutting-down instance's do. What it adopted, in `want`'s
        units."""
        took = 0.0
        for r, pool, i in self.read_budgets(now, launching=want > 0):
            iid, state = i["InstanceId"], i["State"]["Name"]
            if state not in ("pending", "running"):
                log(f"{r.name}: a lost launch made {iid} ({pool.type} in {pool.zone}), {state} already")
                continue
            room = self.room(r) >= pool.spec.vcpus and (
                pool_vcpus(self.hosts)[pool.key] + pool.spec.vcpus <= max(self.pool_cap(r), pool.spec.vcpus))
            skipped = self.boot_skipped(pool, now)
            if want - took > 0 and room and not skipped:
                launched = datetime.datetime.fromisoformat(i["LaunchTime"]).timestamp()
                h = Host(iid, pool.type, pool.zone, pool.spec, pool.price, launched, region=r.name,
                         speed=pool.speed, found=True)
                self.hosts.append(h)
                self.start_boot(h)
                took += pool.spec.slots * pool.speed
                log(f"{r.name}: a lost launch made {iid} ({pool.type} in {pool.zone}), found by its client "
                    f"token; keeping it")
                continue
            if want - took > 0:
                why = "failed boots skip its pool" if skipped else "the run has no room for it"
            else:
                why = "the run holds its launches for failed boots" if held else "the run wants no more"
            log(f"terminating {iid}: a lost launch made it ({pool.type} in {pool.zone}), and {why}")
            r.budget -= pool.spec.vcpus
            f = self.launcher.submit(terminate, r.name, [iid])
            f.add_done_callback(lambda f, iid=iid: f.exception() and log(f"terminating {iid}: {f.exception()}"))
        return took

    def live_vcpus(self, region: str | None = None) -> int:
        return sum(
            h.spec.vcpus for h in self.hosts
            if h.state != "lost" and (region is None or h.region == region)
        )

    def room(self, r: Region) -> int:
        """The vCPUs the run can still launch in the region: what its budget
        leaves there, and --max-vcpus over every region."""
        room = r.budget - self.live_vcpus(r.name)
        if self.args.max_vcpus is not None:
            room = min(room, self.args.max_vcpus - self.live_vcpus())
        return room

    def pool_cap(self, r: Region) -> float:
        """The vCPUs a pool of the region may take: half of what the run may
        have there."""
        if self.args.max_vcpus is None:
            return r.budget / 2
        return min(r.budget, self.args.max_vcpus) / 2

    def pick(self, deficit: float, now: float) -> Pool | None:
        """The pool to launch in next (cheapest) of those not skipped; one
        skipped for a slow boot (Run.slow) only when no other fits."""
        fits = [p for p in self.pools if self.backoff.get(p.key, 0) <= now and not self.boot_skipped(p, now)]
        rest = (
            {name: self.room(r) for name, r in self.regions.items()},
            {name: self.pool_cap(r) for name, r in self.regions.items()},
            pool_vcpus(self.hosts), deficit, self.pinned,
        )
        fast = [p for p in fits if self.slow.get(p.key, 0) <= now]
        return cheapest(fast, *rest) or cheapest([p for p in fits if p not in fast], *rest)

    # -- sizing

    def speed(self, itype: str) -> float:
        """A type's work per slot (speeds); 1 if no row times its CPU."""
        return self.speeds.get(gen_of(itype), 1.0)

    def prefetch_s(self) -> float:
        """The work, in seconds per slot, an instance's queue holds."""
        return max(PREFETCH_S, PREFETCH_TICKS * self.tick_s)

    def expected(self, item: Item) -> float:
        """What an item is expected to take, in seconds of a slot at the
        speed of speed_ref: its prior, else the mean of what its matrix's
        jobs took this run, else DEFAULT_JOB_S."""
        e = self.prior.get(item.job.id)
        if e is not None:
            return e
        # The canary is no matrix's: its first matrix's.
        own = self.owners.get(item.job.id)
        seen = self.seen.get(own[0][0].name if own else self.ms[0].name)
        return statistics.fmean(seen) if seen else DEFAULT_JOB_S

    def work_left(self) -> float:
        """The work left, in slot-seconds: the queued and waiting jobs'
        expected walls, and half theirs for the jobs out."""
        w = sum(self.expected(i) for i in self.queue if i.wid not in self.done)
        w += sum(self.expected(i) for items in self.waiting.values() for i in items)
        w += sum(
            self.expected(i) / 2
            for h in self.hosts if h.state != "lost"
            for i in h.assigned.values() if i.copy != "canary"
        )
        return w

    def boot_s(self) -> float:
        """An instance's boot, launch to ready: the mean of this run's, else
        of the last runs'."""
        got = [b for h in self.hosts if (b := h.boot_s()) is not None]
        return statistics.fmean(got) if got else self.boot_prior

    def wanted(self, now: float) -> float:
        """The capacity (slots times speed) worth launching: with B the boot
        and k --work-per-boot, the work the live instances won't have done
        (1 + k)B from now, over the kB each new slot would then have done. A
        booting instance's capacity counts from when it should be ready."""
        k, b = self.args.work_per_boot, self.boot_s()
        d = (1 + k) * b
        can = 0.0
        for h in self.hosts:
            if h.state == "ready" and h.deadline is not None:
                continue  # an interrupted instance takes nothing more
            elif h.state == "ready":
                can += h.capacity * d
            elif h.state != "lost":
                can += h.capacity * max(0.0, d - max(0.0, h.launched + b - now))
        return (self.work_left() - can) / (k * b)

    def estimate(self) -> dict:
        """What the run should take, before it launches: its work, the
        instances Run.scale would launch for it if every pool had capacity,
        and the model's wall time, a boot then the work over their capacity
        (or the longest job, if longer) and two syncs, and their cost for that
        long; then both times what the last runs took over their model's
        (past_ratios); and the share of the work that rows scaled from
        another step timed (priors). A testbed run's is testbed_estimate's."""
        if self.testbed is not None:
            return self.testbed_estimate()
        work = self.work_left()
        items = [i for i in self.queue if i.wid not in self.done]
        items += [i for w in self.waiting.values() for i in w]
        k, b = self.args.work_per_boot, self.boot_s()
        budgets = {n: r.budget - self.live_vcpus(n) for n, r in self.regions.items()}
        fleet = plan_fleet(self.pools, budgets, self.args.max_vcpus, work / (k * b))
        slots = sum(p.spec.slots for p in fleet)
        capacity = sum(p.spec.slots * p.speed for p in fleet)
        longest = max((self.expected(i) for i in items), default=0.0)
        whole = sum(self.expected(i) for i in items)
        old = sum(self.expected(i) * self.prior_old.get(i.job.id, 0.0) for i in items)
        wall = b + max(work / capacity, longest) + 2 * TICK if slots else None
        cost = sum(p.price + INSTANCE_EXTRA_HOURLY for p in fleet) * wall / 3600 if slots else None
        wall_x, cost_x, runs = past_ratios()
        by_region = collections.Counter()
        for p in fleet:
            by_region[p.region] += p.spec.slots
        # S3: each instance outside the bucket's region fetches the run's
        # binaries across regions (one not built yet weighs as its
        # package's built ones), and the jobs' tables go up, across regions
        # by their slots' share and kept a week, as many bytes a job as the
        # last runs' did.
        names = list(dict.fromkeys([*self.bins, self.duckdb]))
        built = {b: (BIN / b).stat().st_size for b in names if (BIN / b).exists()}
        sizes = [s for b, s in built.items() if b != self.duckdb]
        bins = sum(built.get(b, statistics.fmean(sizes) if sizes else 0) for b in names)
        far = sum(1 for p in fleet if p.region != self.args.s3_region)
        far_share = sum(n for r, n in by_region.items() if r != self.args.s3_region) / slots if slots else 0.0
        up = len(items) * past_stored_per_job()
        s3 = ((far * bins + up * far_share) / GB * S3_INTER_REGION_GB
              + up / GB * S3_STORAGE_GB_MONTH * S3_KEPT_DAYS / 30) if slots else None
        return {
            "jobs": len(items),
            "have_rows": sum(1 for i in self.items.values() if not i.copy and i.wid in self.done),
            "timed": sum(1 for i in items if i.job.id in self.prior),
            "work_slot_h": round(work / 3600, 2),
            "boot_s": round(b),
            "instances": len(fleet),
            "slots": slots,
            "slots_by_region": dict(by_region),
            "model_wall_s": round(wall) if wall else None,
            "model_cost": round(cost, 3) if wall else None,
            "past_runs": runs,
            "wall_s": round(wall * wall_x) if wall else None,
            "cost": round(cost * cost_x, 2) if wall else None,
            "s3_cost": round(s3, 3) if s3 is not None else None,
            "old_step_share": round(old / whole, 2) if whole else 0.0,
            "taken": [{"matrix": m.name, "id": j.id, "arm": j.arm, "commit": j.commit, "key": j.key,
                       "line": self.taken[j.id]}
                      for own in self.owners.values() for m, j in own if j.id in self.taken],
        }

    def testbed_walls(self, items: list[Item]) -> dict[str, tuple[float, str]]:
        """Each testbed item's expected wall, in seconds, and what timed it:
        its matrix's earlier runs of its environment ("rows": the mean of
        their walls, each repeat's [repeat_env] values aside), else run.sh's
        timing ("run.sh", testbed_model_s)."""
        seen: dict[tuple[str, str], list[float]] = {}
        for m in self.ms:
            for r in read_jsonl(m.state / "rows.jsonl"):
                wall = r.get("wall_s") or (r.get("row") or {}).get("wall_s")
                if wall:
                    env = {k: v for k, v in (r.get("env") or {}).items() if k not in m.repeat_env}
                    seen.setdefault((m.name, json.dumps(env, sort_keys=True)), []).append(wall)
        out = {}
        for i in items:
            m = self.owners[i.job.id][0][0] if i.job.id in self.owners else self.ms[0]
            env = {k: v for k, v in self.env_of(i.job).items() if k not in m.repeat_env}
            walls = seen.get((m.name, json.dumps(env, sort_keys=True)))
            out[i.wid] = (statistics.fmean(walls), "rows") if walls else (
                testbed_model_s(self.env_of(i.job), "TABLES_BIN" in m.artifacts), "run.sh")
        return out

    def testbed_bytes(self, items: list[Item]) -> dict[str, tuple[float, str]]:
        """Each testbed item's expected tarball, in bytes, and what sized
        it: the mean of its matrix's earlier fetches of its environment
        ("rows", keyed as testbed_walls keys walls), else its viewer-seconds
        (viewer_s) at the bytes per viewer-second of every recorded fetch
        of its PCAP setting, else of every one ("rate", fetched_rows), else
        at FETCH_BYTES_PER_VIEWER_S ("default")."""
        rows = fetched_rows()
        seen: dict[tuple[str, str], list[int]] = {}
        for m in self.ms:
            for r in read_jsonl(m.state / "rows.jsonl"):
                if r.get("fetch_bytes"):
                    env = {k: v for k, v in (r.get("env") or {}).items() if k not in m.repeat_env}
                    seen.setdefault((m.name, json.dumps(env, sort_keys=True)), []).append(r["fetch_bytes"])
        rate: dict[str | None, float] = {}
        for pcap in {(r.get("env") or {}).get("PCAP") for r in rows} | {None}:
            got = [r for r in rows if pcap is None or (r.get("env") or {}).get("PCAP") == pcap]
            vs = sum(viewer_s(r.get("env") or {}) for r in got)
            if vs:
                rate[pcap] = sum(r["fetch_bytes"] for r in got) / vs
        out = {}
        for i in items:
            m = self.owners[i.job.id][0][0] if i.job.id in self.owners else self.ms[0]
            env = self.env_of(i.job)
            past = seen.get((m.name, json.dumps({k: v for k, v in env.items() if k not in m.repeat_env},
                                                 sort_keys=True)))
            r = rate.get(env.get("PCAP"), rate.get(None))
            out[i.wid] = ((statistics.fmean(past), "rows") if past else (viewer_s(env) * r, "rate") if r
                          else (viewer_s(env) * FETCH_BYTES_PER_VIEWER_S, "default"))
        return out

    def testbed_estimate(self) -> dict:
        """A testbed run's estimate (the module docs): its jobs' walls
        (testbed_walls), a host per group of the first launch's type where
        the budgets have room (plan_fleet), the groups longest first onto
        the least loaded host, a host's first job building its images
        (IMAGES_S), each host billed from its launch through its boot and
        its jobs, the wall the last host's and two syncs (the hosts'
        model, `host_wall_s` and `host_cost`); then both times what the
        last testbed runs took over their hosts' models (past_ratios).

        The out dirs come back over this host's downlink, at the rate the
        last runs' fetches moved (past_downlink): its jobs' tarballs
        (testbed_bytes, `fetch_bytes`) can't all be here before the boot,
        the first job's end (no fetch starts sooner) and their bytes over
        that rate, and two syncs (`downlink_wall_s`). Past the hosts' last
        job ends (the longest host's), that leaves a tail in which the hosts
        wait, each holding its last run until its fetch is done, and are
        billed for the wait: the j-th of n hosts in the order their last
        jobs end waits j/n of the tail (a last wave queued at once is
        fetched in turn), or, if less, the share of the span its last job
        ends at, as the fetches queued behind its last run grow across the
        span (a host done early waits little: an uneven fleet's short hosts
        are not billed by rank: tail_waits). The model's wall and cost are
        the larger of the hosts' and the downlink's; the quote's are the
        larger of the hosts' scaled and the downlink's, which the ratios
        don't scale (`downlink_set` names the walls the bound set). The
        bytes are egress to the internet, billed apart (`egress_cost`,
        EGRESS_USD_PER_GB)."""
        items = [i for i in self.queue if i.wid not in self.done]
        walls = self.testbed_walls(items)
        groups: dict[str, list[Item]] = {}
        for i in items:
            groups.setdefault(i.job.group, []).append(i)
        load = {g: sum(walls[i.wid][0] for i in its) for g, its in groups.items()}
        browser = {g: any(any(k != "native" for k in self.env_of(i.job).get("KINDS", "").split()) for i in its)
                   for g, its in groups.items()}
        b = self.boot_s()
        budgets = {n: r.budget - self.live_vcpus(n) for n, r in self.regions.items()}
        fleet = plan_fleet(self.pools, budgets, self.args.max_vcpus, len(groups), testbed=True)
        busy = [0.0] * len(fleet)
        first = [0.0] * len(fleet)
        images = [set() for _ in fleet]
        for g in sorted(load, key=lambda g: -load[g]):
            if not fleet:
                break
            h = min(range(len(fleet)), key=lambda k: busy[k])
            kind = "browser" if browser[g] else "native"
            # An earlier run's wall holds its images' build already.
            build = kind not in images[h] and walls[groups[g][0].wid][1] == "run.sh"
            if not busy[h]:
                first[h] = walls[groups[g][0].wid][0] + (IMAGES_S[kind] if build else 0)
            busy[h] += load[g] + (IMAGES_S[kind] if build else 0)
            images[h].add(kind)
        sized = self.testbed_bytes(items)
        self.sized_by = collections.Counter(how for _, how in sized.values())
        nbytes = sum(n for n, _ in sized.values())
        rate, rate_runs = past_downlink()
        hourly = [p.price + INSTANCE_EXTRA_HOURLY for p in fleet]
        if fleet:
            span = max(busy)
            fetch_s = min((f for f, n in zip(first, busy) if n), default=0.0) + nbytes / rate
            tail = max(0.0, fetch_s - span)
            held = [n + w for n, w in zip(busy, tail_waits(busy, tail))]
            host_wall, down_wall = b + span + 2 * TICK, b + max(span, fetch_s) + 2 * TICK
            host_cost = sum(c * max(60.0, b + n + TICK) / 3600 for c, n in zip(hourly, busy))
            held_cost = sum(c * max(60.0, b + n + TICK) / 3600 for c, n in zip(hourly, held))
            wall, cost = max(host_wall, down_wall), max(host_cost, held_cost)
        wall_x, cost_x, runs = past_ratios("testbed")
        if fleet:
            down = [w for w, past in (("model", host_wall), ("quote", host_wall * wall_x)) if down_wall > past]
        else:
            wall = cost = None
        by_region = collections.Counter(p.region for p in fleet)
        names = list(dict.fromkeys([*self.bins, *([self.duckdb] if self.stores else [])]))
        built = {n: (BIN / n).stat().st_size for n in names if (BIN / n).exists()}
        # A bundle not built yet weighs as the testbed bundles built here.
        sizes = [s for n, s in built.items() if n != self.duckdb] or [
            p.stat().st_size for p in BIN.glob("testbed-*.tar.gz")]
        bins = sum(built.get(n, statistics.fmean(sizes) if sizes else 0) for n in names)
        far = sum(1 for p in fleet if p.region != self.args.s3_region)
        up = len(items) * past_stored_per_job("testbed") if self.stores else 0.0
        far_share = far / len(fleet) if fleet else 0.0
        s3 = ((far * bins + up * far_share) / GB * S3_INTER_REGION_GB
              + up / GB * S3_STORAGE_GB_MONTH * S3_KEPT_DAYS / 30) if fleet else None
        self.timed_by = collections.Counter(how for _, how in walls.values())
        return {
            "jobs": len(items),
            "have_rows": sum(1 for i in self.items.values() if not i.copy and i.wid in self.done),
            "timed": self.timed_by["rows"],
            "work_slot_h": round(sum(load.values()) / 3600, 2),
            "boot_s": round(b),
            "instances": len(fleet),
            "slots": len(fleet),
            "slots_by_region": dict(by_region),
            "model_wall_s": round(wall) if wall else None,
            "model_cost": round(cost, 3) if wall else None,
            "past_runs": runs,
            "wall_s": round(max(host_wall * wall_x, down_wall)) if wall else None,
            "cost": round(max(host_cost * cost_x, held_cost), 2) if wall else None,
            "s3_cost": round(s3, 3) if s3 is not None else None,
            "host_wall_s": round(host_wall) if wall else None,
            "host_cost": round(host_cost, 3) if wall else None,
            "fetch_bytes": round(nbytes),
            "downlink_bytes_s": round(rate),
            "downlink_runs": rate_runs,
            "downlink_wall_s": round(down_wall) if wall else None,
            "downlink_set": down if wall else [],
            "egress_cost": round(nbytes / GB * EGRESS_USD_PER_GB, 2),
        }

    def say_estimate(self, est: dict) -> str:
        if self.testbed is not None:
            return self.say_testbed_estimate(est)
        timed = f"{est['timed'] / est['jobs']:.0%}" if est["jobs"] else "-"
        old = est.get("old_step_share")
        old = f", {old:.0%} of the work by rows scaled from another step" if old else ""
        head = (
            f"{est['jobs']} jobs to run ({est['have_rows']} more have rows), "
            f"{est['work_slot_h']:.1f} slot-h of work ({timed} of the jobs timed by "
            f"earlier rows{old}), a boot of {est['boot_s']} s, --work-per-boot {self.args.work_per_boot:g}: "
        )
        if not est["slots"]:
            return head + "no pool fits the budget"
        where = ", ".join(f"{n} {r}" for r, n in sorted(est["slots_by_region"].items()))
        out = (
            f"{est['instances']} instances with {est['slots']} slots ({where}), about "
            f"{est['wall_s'] / 60:.1f} min and ${est['cost']:.2f}"
            + (f" of EC2 and ${est['s3_cost']:.2f} of S3" if est.get("s3_cost") is not None else "")
        )
        if est["past_runs"]:
            out += (
                f" (the model's {est['model_wall_s'] / 60:.1f} min and ${est['model_cost']:.2f}, scaled as "
                f"the last {est['past_runs']} runs took over theirs)"
            )
        return head + out

    def say_testbed_estimate(self, est: dict) -> str:
        by = getattr(self, "timed_by", collections.Counter())
        groups = len({i.job.group for i in self.queue if i.wid not in self.done})
        head = (
            f"{est['jobs']} testbed jobs to run in {groups} groups ({est['have_rows']} more have rows), "
            f"{est['work_slot_h']:.1f} host-h of runs ({by['rows']} timed by their matrices' earlier runs, "
            f"{by['run.sh']} by run.sh's timing: lead, SECS + 15 s, tables, images), a boot of "
            f"{est['boot_s']} s: "
        )
        if not est["slots"]:
            return head + "no pool fits the budget"
        where = ", ".join(f"{n} {r}" for r, n in sorted(est["slots_by_region"].items()))
        out = (
            f"{est['instances']} instances of {self.testbed.cores} cores ({where}), about "
            f"{est['wall_s'] / 60:.1f} min and ${est['cost']:.2f}"
            + (f" of EC2 and ${est['s3_cost']:.2f} of S3" if est.get("s3_cost") is not None else "")
        )
        if est["past_runs"]:
            out += (
                f" (the model's {est['model_wall_s'] / 60:.1f} min and ${est['model_cost']:.2f}, the hosts' "
                f"scaled as the last {est['past_runs']} testbed runs took over theirs)"
            )
        sized = getattr(self, "sized_by", collections.Counter())
        gb = est["fetch_bytes"] / GB
        out += (
            f"; ${est['egress_cost']:.2f} of egress, {gb:.1f} GB of out dirs to fetch here ({sized['rows']} sized "
            f"by their matrices' earlier fetches, {sized['rate']} by the recorded bytes per viewer-second, "
            f"{sized['default']} by FETCH_BYTES_PER_VIEWER_S) at {est['downlink_bytes_s'] / 1e6:.0f} MB/s ("
            + (f"the last {est['downlink_runs']} testbed runs' fetches" if est["downlink_runs"]
               else "DOWNLINK_BYTES_S")
            + f"), no sooner than {est['downlink_wall_s'] / 60:.1f} min: "
        )
        down = est["downlink_set"]
        out += ({(): "the downlink bound sets neither wall", ("model",): "the downlink bound sets the model's wall",
                 ("quote",): "the downlink bound sets the quote's wall",
                 ("model", "quote"): "the downlink bound sets the model's wall and the quote's"}[tuple(down)])
        return head + out

    def account(self, now: float, interrupted: bool) -> None:
        """The run's cost, split into boots (launch to ready), jobs (their
        walls) and idle slots, in the log and as a line of costs.jsonl."""
        if self.local or not self.hosts:
            return
        mine = [h for h in self.hosts if not h.adopted]
        start = min((h.launched for h in mine), default=min(h.launched for h in self.hosts))
        cost = sum(h.cost(now) for h in self.hosts)
        boot = sum(
            h.hourly * (min(h.ready_at or now, h.ended or now) - h.launched) / 3600 for h in mine if h.billed()
        )
        busy = sum(h.hourly / h.slots * h.busy_s / 3600 for h in self.hosts if h.billed())
        idle = max(0.0, cost - boot - busy)
        boots = collections.defaultdict(list)
        for h in mine:
            if (b := h.boot_s()) is not None:
                boots[h.region].append(b)
        allboots = [b for v in boots.values() for b in v]
        rec = {
            "run": self.name,
            "kind": "testbed" if self.testbed is not None else "test",
            "began": self.began.isoformat(timespec="seconds"),
            "at": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
            "regions": sorted(self.regions),
            "interrupted": interrupted,
            "jobs": self.ran,
            "wall_s": round(now - start),
            "instances": len(self.hosts),
            "spot_interrupted": sum(1 for h in self.hosts if h.interrupted is not None),
            "unbilled": sum(1 for h in self.hosts if not h.billed()),
            "interruptions": [
                {
                    "id": h.id, "type": h.type, "zone": h.zone,
                    "launched": datetime.datetime.fromtimestamp(h.launched, datetime.UTC).isoformat(
                        timespec="seconds"),
                    "notice_s": round(h.interrupted - h.launched), "end": h.end_code, "billed": h.billed(),
                    "drained_rows": h.drained,
                }
                for h in self.hosts if h.interrupted is not None
            ],
            "peak_slots": self.peak_slots,
            "cost": round(cost, 4),
            "boot_cost": round(boot, 4),
            "busy_cost": round(busy, 4),
            "idle_cost": round(idle, 4),
            "busy_slot_h": round(sum(h.busy_s for h in self.hosts) / 3600, 2),
            "boot_s": round(statistics.fmean(allboots)) if allboots else None,
            "boot_s_by_region": {r: round(statistics.fmean(v)) for r, v in sorted(boots.items())},
            "work_per_boot": self.args.work_per_boot,
            "estimate": self.estimated,
        }
        if self.testbed is not None:
            # The out dirs fetched here: their bytes, egress to the internet,
            # over the seconds any fetch was under way, the downlink's rate
            # (past_downlink).
            with self.fetch_lock:
                spans = list(self.fetch_spans)
            rec.update(fetches=len(spans), fetch_bytes=sum(n for *_, n in spans),
                       fetch_active_s=round(active_s(spans), 1))
        # S3, from the ledger since this controller started: its own, its
        # instances' (an adopted one's from then) and pulls meanwhile. An
        # earlier run of its name (its matrices run before, or this run
        # stopped and run again) has its own line; spend adds later pulls.
        s3 = s3_total(self.name, since=self.began)
        if s3:
            rec["s3"] = {**s3.rec(), "cost": round(s3.cost(), 4)}
        append_jsonl(COSTS, [rec])
        msg = (
            f"{self.ran} jobs in {rec['wall_s'] / 60:.1f} min on {len(self.hosts)} instances "
            f"({self.peak_slots} slots at most): ${cost:.2f}"
        )
        if self.ran:
            msg += f", ${cost / self.ran * 1000:.2f} per 1,000 jobs"
        if rec["spot_interrupted"]:
            msg += f" ({rec['spot_interrupted']} interrupted, {rec['unbilled']} of them unbilled)"
        msg += f"; boots ${boot:.2f}, jobs ${busy:.2f} ({rec['busy_slot_h']:.1f} slot-h), idle ${idle:.2f}"
        if boots:
            msg += "; boot " + ", ".join(f"{r} {s} s" for r, s in rec["boot_s_by_region"].items())
        if rec.get("fetches"):
            gb = rec["fetch_bytes"] / GB
            msg += (f"; fetched {rec['fetches']} out dirs, {gb:.1f} GB (${gb * EGRESS_USD_PER_GB:.2f} of egress)"
                    + (f" at {rec['fetch_bytes'] / rec['fetch_active_s'] / 1e6:.0f} MB/s"
                       if rec["fetch_active_s"] else ""))
        est = self.estimated
        if est and est.get("wall_s"):
            msg += f"; estimated {est['wall_s'] / 60:.1f} min, ${est['cost']:.2f}"
        log(msg)
        if s3:
            log(f"S3 {s3.text()}")

    @contextlib.contextmanager
    def held(self):
        """Holds a ^C (or SIGTERM, SIGHUP) back until the block is done: an
        instance being launched is tracked before the run stops, and so
        terminated."""
        self.holding = True
        try:
            yield
        finally:
            self.holding = False
            if self.deferred:
                self.deferred = False
                log("a signal came during a launch, which has answered; stopping")
                raise KeyboardInterrupt

    def scale(self, now: float) -> None:
        live = [h for h in self.hosts if h.state != "lost"]
        # A new instance takes only queued jobs (take): with none queued or
        # waiting it would boot to nothing, and retire_idle terminates it.
        # Nor would a lost launch's instance: take_lost terminates any it
        # finds, here and while launches wait.
        if not (self.queue or self.waiting):
            self.take_lost(now, 0.0)
            return
        if self.testbed is not None:
            # A host per group, and a host with nothing assigned takes one.
            groups = {i.job.group for i in self.queue if i.wid not in self.done}
            deficit = len(groups) - sum(1 for h in live if not h.assigned)
        else:
            # A slot per job at most, and only the capacity whose work pays
            # for its boot (wanted).
            waiting = sum(len(w) for w in self.waiting.values())
            demand = len(self.queue) + waiting + sum(len(h.assigned) for h in live)
            deficit = min(demand - sum(h.slots for h in live), self.wanted(now))
        # Boots failing as no one scope explains (boots_held), with instances
        # up or not: none is launched while some still boot, one of which
        # may pass, and the instances up run what's left. With none left the
        # run stops.
        held = self.boots_held(now)
        if held is None and self.launches_held:
            self.launches_held = False
            log("launching again: " + ("a boot passed" if not self.boot_since_pass else "the pools' skips lapsed"))
        if deficit > 0 and held is not None:
            if not live:
                raise SystemExit(f"instances keep failing to bootstrap: {held}, and none is up; "
                                 f"the last: {self.boot_why}; stopping")
            self.take_lost(now, 0.0, held=True)
            if not self.launches_held:
                self.launches_held = True
                booting = sum(1 for h in live if h.state == "booting")
                up = sum(1 for h in live if h.state == "ready")
                log(f"{held}; launching none"
                    + (f" until one of the {booting} booting passes" if booting else "")
                    + (f", the {up} instances up running what's left" if up else ""))
            return
        # The budgets the launches read, and the lost launches' instances
        # they find, which take the deficit's first share.
        deficit -= self.take_lost(now, deficit)
        # The tick's launches, planned first: each counts against the
        # budgets the next pick reads, as a host not yet launched.
        plan: list[tuple[Pool, Region, Host]] = []
        while deficit > 0 and len(plan) < MAX_LAUNCHES:
            pool = self.pick(deficit, now)
            if pool is None:
                # Said with instances up too when failed boots skip pools:
                # the run then runs on fewer than it wants.
                skipped = sum(1 for p in self.pools if self.boot_skipped(p, now))
                if not plan and (not live or skipped) and now - self.last_stuck > 60:
                    self.last_stuck = now
                    log("no pool fits the budget or has capacity"
                        + (f", {skipped} of the {len(self.pools)} skipped for failed boots" if skipped else "")
                        + "; waiting")
                break
            # An instance of twice the capacity wanted or more waits, unless
            # the run has none.
            if self.testbed is None and deficit < pool.spec.slots * pool.speed / 2 and (live or plan):
                break
            r = self.regions[pool.region]
            record_region(r.name)
            h = Host("", pool.type, pool.zone, pool.spec, pool.price, now, region=r.name, speed=pool.speed)
            self.hosts.append(h)
            plan.append((pool, r, h))
            if self.testbed is not None and self.pinned is None:
                self.pinned = pool.type
            deficit -= pool.spec.slots * pool.speed
        if not plan:
            return
        # Every launch at once; each launched one is kept before an error
        # stops the run, so none is left behind.
        failure = None
        with self.held():
            futs = [self.launcher.submit(launch, self.name, pool, r, self.user_data) for pool, r, _ in plan]
            for (pool, r, h), fut in zip(plan, futs):
                try:
                    hid = fut.result()
                except AwsError as e:
                    self.hosts.remove(h)
                    # Its failure, not the tick's start: a launch tried
                    # through an outage fails minutes after it (aws_cli),
                    # and a skip from the start would have lapsed already.
                    failed_at = time.time()
                    if e.token is not None:
                        r.lost[e.token] = (pool, failed_at)
                    if e.code in CAPACITY_ERRORS:
                        log(f"{pool.type} in {pool.zone}: {e.code}; skipping it for {POOL_BACKOFF // 60} min")
                        self.backoff[pool.key] = failed_at + POOL_BACKOFF
                    elif e.code in QUOTA_ERRORS:
                        # The region takes no more until its quota is read
                        # again: what counts against it can lag what's
                        # running.
                        r.budget = self.live_vcpus(r.name)
                        r.next_budget = failed_at + BUDGET_REFRESH
                        log(f"{r.name}: {e.code}: its budget is {r.budget} vCPUs for {BUDGET_REFRESH // 60} min")
                    elif e.code in THROTTLE_ERRORS or aws_transient(str(e)):
                        # A throttle (THROTTLE_BACKOFF), or an outage past
                        # aws_cli's tries (no answer, a 5xx), which minutes
                        # of tries didn't outlast: the region waits as a
                        # pool AWS has no capacity in does (POOL_BACKOFF).
                        # An instance it may have made is launch's to find,
                        # else its token's (take_lost).
                        wait = THROTTLE_BACKOFF if e.code in THROTTLE_ERRORS else POOL_BACKOFF
                        until = failed_at + wait
                        for p in r.pools:
                            self.backoff[p.key] = max(self.backoff.get(p.key, 0), until)
                        log(f"{r.name}: {e.code or 'no answer'}; no launches there for {wait} s")
                    elif e.code == "AuthFailure.ServiceLinkedRoleCreationNotPermitted":
                        failure = failure or SystemExit(
                            "the account's first spot instance needs the Spot service-linked role; an "
                            "admin creates it once: aws iam create-service-linked-role "
                            "--aws-service-name spot.amazonaws.com"
                        )
                    else:
                        failure = failure or e
                    continue
                except Exception as e:
                    self.hosts.remove(h)
                    failure = failure or e
                    continue
                # Its launch, not the tick's start: the calls take seconds.
                h.id, h.launched = hid, time.time()
                self.start_boot(h)
                log(f"launched {hid}: {pool.type} in {pool.zone}, {pool.spec.slots} slots, "
                    f"${pool.price:.3f}/h")
        if failure is not None:
            raise failure

    def ends_soon(self, now: float) -> bool:
        """Whether the busy instances alone finish the run within
        RETIRE_WITHIN_S, with nothing queued for an idle one to take: the
        busiest's own jobs (over its slots, or its longest, a running one
        counting half), and what waits on rows (verification copies,
        derived jobs) over all of theirs; and whether the run wants no more
        capacity (wanted), so none would be launched back. Queued work
        counts out: a large fleet's whole run can fit in RETIRE_WITHIN_S,
        and its instances still booting are what would run it."""
        if any(i.wid not in self.done for i in self.queue):
            return False
        busy = [h for h in self.hosts if h.state == "ready" and h.assigned and h.deadline is None]
        if not busy or self.wanted(now) > 0:
            return False

        def drain(h: Host) -> float:
            rem = [
                self.expected(i) * (0.5 if i.wid in h.running else 1) / h.speed
                for i in h.assigned.values() if i.copy != "canary"
            ]
            return max(sum(rem) / h.slots, max(rem, default=0.0))

        waiting = sum(self.expected(i) for items in self.waiting.values() for i in items)
        return max(map(drain, busy)) + waiting / sum(h.capacity for h in busy) < RETIRE_WITHIN_S

    def retire_idle(self, now: float) -> None:
        """Terminates the instances with nothing to do: once nothing is
        queued or waiting, a booting one this run launched (nothing would
        give it a job, and scale launches none back) and a ready one whose
        data has landed; while jobs wait on rows, booting and idle ones once
        the run ends soon (ends_soon). A job queued, or queued again (its
        instance lost, its data lost), keeps the booting ones. One retired
        as it boots is the run's choice, not a failed boot: lost before its
        boot ends, it skips no pool (boots)."""
        if self.queue or self.waiting:
            if not self.ends_soon(now):
                return
            self.terminate_now(
                [h for h in self.hosts
                 if h.state in ("booting", "ready") and not h.assigned and not h.stored and h.deadline is None
                 and h.id],
                f"the run ends within {RETIRE_WITHIN_S} s without it",
            )
            return
        # An adopted one boots to the jobs and data an earlier run left it,
        # which it tells once synced, and stays. One whose data hasn't all
        # landed is asked to flush (tick), and waits.
        booting = [h for h in self.hosts if h.state == "booting" and not h.assigned and h.id]
        idle = []
        for h in self.hosts:
            if h.state != "ready" or h.assigned or h.stored:
                continue
            if h.ends_itself():
                self.lose(h, "nothing left for it while it drained; left for AWS to reclaim",
                          terminate_it=False)
            elif h.deadline is not None:
                self.lose(h, f"its store is broken ({h.broken}) and it holds nothing")
            else:
                idle.append(h)
        self.terminate_now(booting, "nothing left to boot for")
        self.terminate_now(idle, "nothing left for it")

    def terminate_now(self, hosts: list[Host], why: str) -> None:
        """Terminates `hosts` at once: each its own call on the launcher's
        threads, none waited for, so the loop goes on (one call after
        another, ~1.3 s each, kept an instance billing until its turn), and
        a failed call is logged. Each ends as a lost host does (end_host)."""
        for h in hosts:
            log(f"terminating {h.id}: {why}")
            self.end_host(h)
            f = self.launcher.submit(terminate, h.region, [h.id])
            f.add_done_callback(lambda f, hid=h.id: f.exception() and log(f"terminating {hid}: {f.exception()}"))

    def terminate_all(self) -> None:
        """Terminates the run's instances: those it tracks, each in its
        region, then any its tag finds in a region it may have used (one
        whose launch never answered), but those AWS is reclaiming."""
        for h in self.hosts:
            if h.state != "lost" and h.ends_itself():
                self.end_host(h)
        live = [h for h in self.hosts if h.state != "lost"]
        if live:
            log(f"terminating {len(live)} instances")
        by_region = collections.defaultdict(list)
        for h in live:
            by_region[h.region].append(h.id)
        gone = set()
        for r, ids in sorted(by_region.items()):
            try:
                terminate(r, ids)
                gone.update(ids)
            except AwsError as e:
                log(f"{r}: terminating {', '.join(ids)}: {e}")
        for h in live:
            self.end_host(h)
        # What the tag finds still up is terminated (again): a terminate
        # that failed, one the listing doesn't show yet, or an instance the
        # run never tracked, which is the one worth a word.
        known = {h.id for h in self.hosts}
        reclaiming = {h.id for h in self.hosts if h.interrupted is not None and h.reclaimed is None}
        if reclaiming:
            log(f"leaving {len(reclaiming)} interrupted instances for AWS to reclaim: "
                + ", ".join(sorted(reclaiming)))
        for r, got in in_regions(lambda r: farm_instances(r, self.name), self.sweep).items():
            if isinstance(got, BaseException):
                log(f"{r}: CAN'T LIST the run's instances ({got}); "
                    f"`farm.py down --run {self.name}` terminates any left")
                continue
            left = [
                i["InstanceId"] for i in got
                if i["State"]["Name"] != "shutting-down" and i["InstanceId"] not in gone | reclaiming
            ]
            untracked = [i for i in left if i not in known]
            if untracked:
                log(f"{r}: terminating {len(untracked)} instances of the run it didn't track: "
                    f"{', '.join(untracked)}")
            try:
                terminate(r, left)
            except AwsError as e:
                log(f"{r}: terminating {', '.join(left)}: {e}")

    # -- the loop

    def setup_aws(self) -> None:
        key = Path(self.args.ssh_key).expanduser()
        if not key.exists() or not Path(f"{key}.pub").exists():
            sys.exit(f"{key} or its .pub is missing (--ssh-key, $STRIMS_FARM_SSH_KEY, ssh_key in {CONFIG})")
        self.ssh = Ssh(key, self.state)
        if self.stores:
            if not self.args.s3_bucket:
                sys.exit(f"a run of test matrices, or of testbed ones with tables, puts its data in S3: "
                         f"--s3-bucket (s3_bucket in {CONFIG})")
            self.ship_duckdb()
        if self.args.s3_bucket:
            self.s3_bins = Binaries(self.args.s3_bucket, self.args.s3_region, self.s3_count)
            try:
                self.s3_bins.upload(self.bins)
            except RuntimeError as e:
                log(f"binaries stay off S3 (instances copy them from here): {e}")
                self.s3_bins = None
        names = self.args.regions
        self.sweep = sorted(set(names) | recorded_regions())
        cidr = public_cidr()

        def setup(name: str) -> Region:
            vpc, zones = network(name)
            return Region(name, ensure_key(name, key), zones, ensure_sg(name, vpc, cidr), image(name))

        self.regions = dict(in_regions_or_exit(setup, names))
        self.families = self.args.families.split(",")
        self.find_pools()
        if not self.pools:
            sys.exit("no instance type fits (families, sizes, slot_mem_gib or host_cores, regions)")
        self.backoff: dict[tuple[str, str], float] = {}
        # Pools skipped for a slow boot until then, but for when no other
        # fits (boot_slow).
        self.slow: dict[tuple[str, str], float] = {}
        self.last_stuck = 0.0
        minutes = int(self.args.hours * 60)
        self.user_data = self.state / "user-data.sh"
        self.user_data.write_text(user_data(minutes, self.link_check() if self.testbed is not None else None))
        if self.testbed is None:
            canary = self.ms[0].canary_job()
            self.canary_item = Item(canary, "canary")
            self.items[self.canary_item.wid] = self.canary_item
            self.canary_trace = self.local_canary()
        # Instances a previous controller left running, in any region.
        def adoptable(r: str) -> list[tuple[dict, Spec | None]]:
            found = [i for i in farm_instances(r, self.name) if i["State"]["Name"] in ("pending", "running")]
            if not found:
                return []
            types = sorted({i["InstanceType"] for i in found})
            sp = specs(r, self.slot_mem_gib, types=types, testbed=self.testbed)
            return [(i, sp.get(i["InstanceType"])) for i in found]

        # From here a signal waits for the setup's end, then stops the run
        # through its cleanup (run): instances it adopts are the run's.
        self.holding = True
        for r, found in in_regions_or_exit(adoptable, self.sweep).items():
            for i, spec in found:
                if spec is None:
                    continue
                zone = i["Placement"]["AvailabilityZone"]
                price = next((p.price for p in self.pools if p.key == (i["InstanceType"], zone)), 0.0)
                launched = datetime.datetime.fromisoformat(i["LaunchTime"]).timestamp()
                h = Host(
                    i["InstanceId"], i["InstanceType"], zone, spec, price, launched,
                    state="adopting", region=r, adopted=True, speed=self.speed(i["InstanceType"]),
                )
                self.hosts.append(h)
                self.start_boot(h)
                if self.testbed is not None and self.pinned is None:
                    self.pinned = h.type
                log(f"adopting {h.id} ({h.type} in {h.zone})")
        self.read_budgets(time.time())
        if self.speeds:
            log(f"work per slot against {self.speed_ref}: " + ", ".join(
                f"{g} {v:.2f}" for g, v in sorted(self.speeds.items(), key=lambda kv: -kv[1])
            ))
        log("best pools: " + ", ".join(
            f"{p.type}@{self.where(p.zone)} {p.spec.slots} slots x{p.speed:.2f} "
            f"${p.per_work * 1000:.1f}m/slot-h" + (f" of {self.speed_ref}" if self.speeds else "")
            for p in self.pools[:5]
        ))
        self.estimated = self.estimate()
        log("estimate: " + self.say_estimate(self.estimated))

    def link_check(self) -> str:
        """The run's testbed arms' link check (link_check), from their
        bundles, each unpacked once beside the run's state."""
        arms: dict[str, list[str]] = {}
        for m in self.ms:
            if m.kind == "testbed":
                for arm, source in m.sources.items():
                    arms.setdefault(m.bin_name(source), []).append(f"{m.name} {arm}")
        with tempfile.TemporaryDirectory(dir=self.state, prefix="bundles.") as d:
            roots = {}
            for name, labels in sorted(arms.items()):
                root = Path(d) / name.removesuffix(".tar.gz")
                with tarfile.open(BIN / name) as t:
                    t.extractall(root, filter="data")
                roots[", ".join(labels)] = root
            return link_check(roots)

    def estimate_only(self) -> dict:
        """`estimate`: the run's estimate, printed and returned, with nothing
        changed in AWS (no key pair, security group or launch)."""
        def setup(name: str) -> Region:
            _, zones = network(name)
            return Region(name, "", zones, "", ("", ""))

        self.regions = dict(in_regions_or_exit(setup, self.args.regions))
        self.families = self.args.families.split(",")
        self.find_pools()
        if not self.pools:
            sys.exit("no instance type fits (families, sizes, slot_mem_gib, regions)")
        self.read_budgets(time.time())
        unbuilt = [
            f"{m.name} {arm}" for m in self.ms for arm, s in m.sources.items()
            if m.kind == "test" and bin_hash(m.bin_name(s)) is None
        ]
        if unbuilt:
            print(f"not built yet, so their jobs count as having no rows: {', '.join(unbuilt)}")
        est = self.estimate()
        print(self.say_estimate(est))
        return est

    def where(self, zone: str) -> str:
        """A zone as the log shows it: its letter, or all of it when the
        run spans regions."""
        return zone if len(self.regions) > 1 else zone[-1]

    def find_pools(self) -> None:
        """Every region's pools with their speed, in one ranking; a region
        whose prices can't be read again keeps the pools it had."""
        def find(r: str) -> list[Pool]:
            return pools(
                r, self.slot_mem_gib, self.families, self.args.max_instance_cores,
                self.regions[r].zones, self.testbed,
            )

        for r, got in in_regions(find, list(self.regions)).items():
            if isinstance(got, BaseException):
                if not self.priced:
                    sys.exit(f"{r}: finding its pools: {got}")
                log(f"{r}: finding its pools: {got}; keeping the last")
            else:
                self.regions[r].pools = got
        self.pools = sorted(
            (dataclasses.replace(p, speed=self.speed(p.type)) for r in self.regions.values() for p in r.pools),
            key=pool_order,
        )
        self.priced = time.time()

    def ship_duckdb(self) -> None:
        """The pinned DuckDB CLI as one of the run's binaries, for its
        hosts' stores."""
        dst = BIN / self.duckdb
        if not dst.exists():
            BIN.mkdir(parents=True, exist_ok=True)
            tmp = dst.with_suffix(".tmp")
            shutil.copy2(worker.store().duckdb_bin(), tmp)
            os.replace(tmp, dst)
        if self.duckdb not in self.bins:
            self.bins.append(self.duckdb)

    def setup_local(self) -> None:
        if self.stores:
            self.ship_duckdb()
            # Flushes go straight into the cache, as `pull` would put them.
            self.sink_dir = worker.store().cache_root() / "cache" / "farm"
        if self.testbed is not None:
            slots = 1
        else:
            slots = self.args.slots or max(1, (os.cpu_count() or 2) // 2)
        self.local_slots = slots
        self.local_hosts = 0
        # From here a signal waits for the setup's end, then stops the run
        # through its cleanup (run), which stops the worker.
        self.holding = True
        self.replace_local()

    def replace_local(self) -> None:
        """--local's host: a new one at the start, and for one lost (an
        interruption's test, --imds-url), as an instance would be launched."""
        if self.stopping.is_set():
            return
        n = self.local_hosts
        self.local_hosts += 1
        hid = "local" if n == 0 else f"local-{n}"
        self.local_dir = self.state / hid
        (self.local_dir / "bin").mkdir(parents=True, exist_ok=True)
        for b in self.bins:
            dst = self.local_dir / "bin" / b
            if not dst.exists():
                shutil.copy2(BIN / b, dst)
        slots = self.local_slots
        h = Host(hid, "local", "-", Spec(slots, slots, 0, slots), 0.0, time.time(), state="ready", dir=self.local_dir)
        if self.stores:
            (self.local_dir / "policy.json").write_text(json.dumps({"dir": str(self.sink_dir)}))
        self.hosts.append(h)
        self.start_local(h)

    def start_local(self, h: Host) -> None:
        # Only the first polls --imds-url: its replacement isn't interrupted.
        imds = ["--imds", "--imds-url", self.args.imds_url] if self.args.imds_url and h.id == "local" else []
        self.serves.append(subprocess.Popen(
            [sys.executable, str(HERE / "worker.py"), "serve", "--dir", str(h.dir),
             "--slots", str(self.local_slots), "--job-timeout", str(self.args.job_timeout),
             "--idle-minutes", str(min(5.0, self.args.idle_minutes)),
             "--min-free-mb", str(int(self.slot_mem_gib * 1024)),
             *imds, *self.store_args(h, h.dir, None)],
            stdin=subprocess.DEVNULL,
        ))

    def progress(self, now: float) -> None:
        total = sum(1 for i in self.items.values() if i.copy != "canary")
        ndone = len(self.done)
        live = [h for h in self.hosts if h.state != "lost"]
        out = sum(len(h.assigned) for h in live)
        spend = sum(h.cost(now) for h in self.hosts)
        kinds = collections.Counter(
            f"{h.type}@{self.where(h.zone)}:{'draining' if h.deadline is not None else h.state}" for h in live
        )
        eta = ""
        capacity = sum(h.capacity for h in live if h.state == "ready")
        if capacity and (self.prior or any(self.seen.values())):
            eta = f", about {self.work_left() / capacity / 60:.0f} min left"
        waiting = sum(len(w) for w in self.waiting.values())
        log(
            f"{ndone}/{total} done ({self.failed} failed, {self.verified} verified, "
            f"{self.mismatches} mismatched), {out} out, {len(self.queue)} queued"
            + (f", {waiting} waiting" if waiting else "") + "; "
            + (", ".join(f"{k} x{n}" for k, n in sorted(kinds.items())) or "no instances")
            + (f"; ${spend:.2f}" if not self.local else "") + eta
        )

    def tick(self, now: float) -> None:
        if not self.local:
            if now - self.priced > PRICE_REFRESH:
                self.find_pools()
            self.refresh(now)
            self.boots()
        self.drained(now)
        ready = [h for h in self.hosts if h.state == "ready"]
        # An instance with nothing left to run and data not landed is asked
        # to flush, once nothing waits in the queue for it.
        nothing = not any(i.wid not in self.done for i in self.queue)
        batches = {}
        for h in ready:
            jobs = self.take(h)
            h.flush_wanted = bool(h.stored) and not h.assigned and nothing
            batches[h.id] = (jobs, list(h.acks), list(h.flush_acks), h.flush_wanted)
        futs = {h.id: self.pool.submit(self.exchange, h, *batches[h.id]) for h in ready}
        for h in ready:
            try:
                reply = futs[h.id].result()
            except Exception as e:
                h.failing_since = h.failing_since or now
                if now - h.failing_since > SSH_GRACE:
                    self.lose(h, f"no sync for {SSH_GRACE // 60} min: {e}", terminate_it=not h.ends_itself())
                continue
            h.failing_since = None
            _, sent, sent_flushes, _ = batches[h.id]
            h.acks = h.acks[len(sent):]
            h.flush_acks = h.flush_acks[len(sent_flushes):]
            self.absorb(h, reply)
        if self.testbed is None:
            self.refill([h for h in ready if h.state == "ready"])
        # Durable before the next sync acks them.
        self.flush_rows()
        self.flush_s3()
        if not self.local:
            self.retire_idle(now)
            self.scale(now)
            self.peak_slots = max(self.peak_slots, sum(h.slots for h in self.hosts if h.state != "lost"))

    def refill(self, hosts: list[Host]) -> None:
        """A second sync for each instance with room once the first has told
        what finished, which the first's jobs were picked without: short
        jobs would otherwise wait a tick for slots that came free. One that
        fails gives its jobs back to the queue."""
        more = {h.id: (h, self.take(h)) for h in hosts if self.queue}
        futs = {hid: self.pool.submit(self.exchange, h, jobs, []) for hid, (h, jobs) in more.items() if jobs}
        for hid, fut in futs.items():
            h, jobs = more[hid]
            try:
                reply = fut.result()
            except Exception:
                for item in jobs:
                    h.assigned.pop(item.wid, None)
                    self.took[item.job.id].discard(h.id)
                self.queue.extendleft(reversed(jobs))
                continue
            self.absorb(h, reply)

    def finished(self) -> bool:
        """Every job has a row, and every row's data has landed."""
        live = [h for h in self.hosts if h.state != "lost"]
        return not self.queue and not self.waiting and not any(
            i.copy != "canary" for h in live for i in h.assigned.values()
        ) and not any(h.stored for h in live)

    def run(self) -> int:
        self.state.mkdir(parents=True, exist_ok=True)
        (self.state / "matrices").write_text("".join(f"{m.name}\n" for m in self.ms))
        for m in self.ms:
            log.open(m.state / "farm.log")
        log(time.strftime("%Y-%m-%d %Z"))  # lines carry local times of day: spend dates runs by this
        to_run = sum(1 for i in self.items.values() if i.wid not in self.done)
        # The jobs whose key an earlier job of the run has, which run as it.
        keyed = sum(len({j.id for _, j in own}) - 1 for own in self.owners.values())
        if len(self.ms) == 1:
            m = self.ms[0]
            log(f"{m.name}: {self.njobs[m.name]} jobs over {len(m.arms)} arms, {to_run} to run"
                + (f"; {keyed} of them share another's key, and run as it" if keyed else ""))
        else:
            for m in self.ms:
                log(f"{m.name}: {self.njobs[m.name]} jobs over {len(m.arms)} arms")
            shared = sum(1 for own in self.owners.values() if len({o.name for o, _ in own}) > 1)
            log(f"{self.name}: {len(self.owners)} jobs, {shared} of them in more than one matrix"
                + (f", and {keyed} more that share one's key run as it" if keyed else "") + f"; {to_run} to run")
        self.share_rows()
        for jid in [j for j in self.waiting if j in self.rows]:
            self.release(jid)
        interrupted = False
        crashed: Exception | None = None
        # A stop the run decides on (a SystemExit: the canary's trace
        # differs, SSH refuses the key, boots keep failing with none up): it
        # winds down and cleans up as an interrupted run does, --keep or
        # not, and exits with its reason.
        stopped: SystemExit | None = None
        last_progress = 0.0

        # No log() here: the handler runs on the main thread, which may hold
        # its lock.
        def interrupt(*_):
            if self.stopping.is_set():
                with contextlib.suppress(OSError):
                    os.write(2, b"stopping already; cleaning up first\n")
                return
            if self.holding:
                self.deferred = True
                return
            raise KeyboardInterrupt

        # A signal in the setup stops the run at once until the setup starts
        # a host (setup_local's worker, setup_aws's adopted instances); from
        # then it's held (self.holding) until the setup ends, and stops the
        # run below, through its cleanup.
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, interrupt)
        if self.local:
            self.setup_local()
        else:
            self.setup_aws()
        try:
            self.holding = False
            if self.deferred:
                self.deferred = False
                log("a signal came as the run set up its hosts; stopping")
                raise KeyboardInterrupt
            if self.testbed is not None:
                self.sweep_fetches()
            last_tick = None
            while not self.finished():
                self.wake.clear()
                now = time.time()
                if last_tick is not None:
                    self.tick_s += 0.3 * (now - last_tick - self.tick_s)
                last_tick = now
                self.tick(now)
                if now - last_progress >= 60 or self.finished():
                    self.progress(now)
                    last_progress = now
                if not self.finished():
                    # Interrupted instances, and those flushing at the end,
                    # are synced the sooner.
                    draining = any(h.state == "ready" and (h.deadline is not None or h.stored and not h.assigned)
                                   for h in self.hosts)
                    # A tick starts a period after the last one began: its
                    # work counts in the period, not on top of it.
                    period = 2 if self.local else DRAIN_TICK if draining else TICK
                    self.wake.wait(max(0.0, period - (time.time() - now)))
            # Ack what's left, so a kept instance's worker can go idle.
            self.flush_rows()
            for h in self.hosts:
                if h.state != "lost" and (h.acks or h.flush_acks):
                    try:
                        self.sync(h, [], h.acks, h.flush_acks)
                    except Exception:
                        pass
        except KeyboardInterrupt:
            interrupted = True
            log("interrupted")
        except SystemExit as e:
            stopped = e
            log(f"stopping: {e.code}")
        except Exception as e:
            crashed, interrupted = e, True
            log(f"CRASHED: {e!r}\n{traceback.format_exc().rstrip()}")
        finally:
            self.stopping.set()
            self.flush_rows()
            self.flush_s3()
            # What the instances hold goes up before they do; kept ones
            # (--keep) are the next run's to sync.
            if not (interrupted and self.args.keep):
                try:
                    self.wind_down("the controller crashed" if crashed else "interrupted" if interrupted
                                   else "the run stops" if stopped else "the run ends")
                except Exception as e:
                    log(f"winding down: {e!r}")
            if self.local:
                # A worker may be one a previous controller started, or
                # this one's, before it has written its pid.
                for h in self.hosts:
                    try:
                        os.kill(int((h.dir / "serve.pid").read_text()), signal.SIGTERM)
                    except (OSError, ValueError, TypeError):
                        pass
                for p in self.serves:
                    p.terminate()
                for p in self.serves:
                    p.wait()
            elif not (interrupted and self.args.keep):
                self.terminate_all()
                self.settle_interrupted()
            else:
                kept = collections.Counter(h.region for h in self.hosts if h.state != "lost")
                if kept:
                    log("keeping " + ", ".join(f"{n} in {r}" for r, n in sorted(kept.items()))
                        + f"; `farm.py down --run {self.name}` terminates them")
            self.pool.shutdown(wait=False, cancel_futures=True)
            self.fetcher.shutdown(wait=False, cancel_futures=True)
            self.booter.shutdown(wait=False, cancel_futures=True)
            self.progress(time.time())
            if not self.local and self.hosts:
                used = collections.Counter(f"{h.type} in {h.zone}" for h in self.hosts)
                log("instances: " + ", ".join(f"{k} x{n}" for k, n in sorted(used.items())))
            self.flush_s3()  # the terminations' manifest checks
            if not (interrupted and self.args.keep):
                self.close_journals()
            # A run that stopped short times no estimate (past_ratios).
            self.account(time.time(), interrupted or stopped is not None)
            undone = sum(1 for w, i in self.items.items() if i.copy != "canary" and w not in self.done)
            if undone:
                total = sum(1 for i in self.items.values() if i.copy != "canary")
                log(f"{undone} of {total} jobs left undone")
        if crashed is not None:
            raise crashed
        if stopped is not None:
            raise stopped
        if interrupted:
            return 130
        for m in self.ms:
            if len(self.ms) > 1:
                print(f"\n{m.name}:\n")
            report(m, [], None)
        return 1 if self.mismatches or self.failed or undone else 0


# --- report -------------------------------------------------------------


def median(v: list[float]) -> float:
    return sorted(v)[len(v) // 2]


AGGS = {"mean": statistics.fmean, "median": median, "min": min, "max": max, "sum": sum}


def fmt(x: float | None) -> str:
    if x is None:
        return "–"
    if float(x).is_integer() and abs(x) < 1e15:
        return str(int(x))
    a = abs(x)
    return f"{x:.0f}" if a >= 100 else f"{x:.2f}" if a >= 1 else f"{x:.4f}"


def short(key: str) -> str:
    for prefix in ("STRIMS_SIM_", "SIM_"):
        if key.startswith(prefix):
            return key.removeprefix(prefix).lower()
    return key


def report(matrix: Matrix, where: list[str], group: list[str] | None) -> None:
    # A run's matrix resolved its arms when it began: its report is of its
    # own jobs, though a ref moved since.
    if not matrix.commits:
        matrix.resolve()
    if matrix.kind == "testbed":
        if where or group:
            sys.exit(f"{matrix.path}: a testbed matrix's report takes no --where or --group: its runs' results "
                     "are the lake's")
        testbed_report(matrix)
        return
    jobs = matrix.jobs()
    ids = {j.id for j in jobs}
    keys = {j.id: j.key for j in jobs if j.key}
    recs = read_jsonl(matrix.state / INDEX)
    # A job's first row of its key, else its first.
    first: dict[str, dict] = {}
    for r in recs:
        if r["id"] in ids:
            f = first.setdefault(r["id"], r)
            if f is not r and r.get("key") and r.get("key") == keys.get(r["id"]) != f.get("key"):
                first[r["id"]] = r
    stale = len({r["id"] for r in recs} - ids)
    group = group or matrix.group
    conds = [w.split("=", 1) for w in where]

    def value(rec: dict, key: str) -> str:
        if key in ("arm", "test"):
            return rec.get(key, "")
        env = rec["env"]
        for k in (key, f"SIM_{key.upper()}", f"STRIMS_SIM_{key.upper()}"):
            if k in env:
                return env[k]
        # The line's own fields: host, zone, ...
        v = rec.get(key)
        return "" if v is None or isinstance(v, dict) else str(v)

    groups: dict[tuple, list[dict]] = {}
    for j in jobs:
        rec = first.get(j.id)
        if rec is None or any(value(rec, k) != v for k, v in conds):
            continue
        groups.setdefault(tuple(value(rec, g) for g in group), []).append(rec)

    heads, cols = [], []
    # A column's fields by their current names (vocab.resolve), as its
    # rows hold them (current_row).
    name = lambda f: vocab.resolve(f, matrix.sim)
    for spec in matrix.columns:
        field, _, aggs = spec.partition(":")
        if aggs == "ratio":
            num, den = field.split("/")
            heads.append(f"{field} %")
            cols.append(("ratio", name(num), name(den)))
        else:
            for a in (aggs or "mean").split(","):
                heads.append(f"{field} {a}")
                cols.append(("agg", name(field), a))
    print("| " + " | ".join([*map(short, group), "n", *heads]) + " |")
    print("|" + "---|" * (len(group) + 1 + len(heads)))
    for key, recs in groups.items():
        rows = [current_row(matrix.sim, r["row"]) for r in recs]
        cells = [*key, str(len(rows))]
        for kind, a, b in cols:
            if kind == "ratio":
                vs = [(r.get(a), r.get(b)) for r in rows if r.get(a) is not None and r.get(b) is not None]
                den = sum(d for _, d in vs)
                cells.append(f"{100 * sum(n for n, _ in vs) / den:.1f}" if den else "–")
            else:
                vs = [r[a] for r in rows if r.get(a) is not None]
                cells.append(fmt(AGGS[b](vs)) if vs else "–")
        print("| " + " | ".join(cells) + " |")
    report_notes(matrix, ids, first, stale)


def report_notes(matrix: Matrix, ids: set[str], first: dict[str, dict], stale: int) -> None:
    """A report's closing line: how many of the matrix's jobs have rows
    (`first`: a job's row), the rows of jobs it no longer has (`stale`),
    the trace mismatches, the jobs that failed and those missing."""
    missing = len(ids) - len(first)
    notes = [f"{len(first)}/{len(ids)} jobs have rows"]
    if stale:
        notes.append(f"{stale} rows of other commits or configs ignored")
    mism = [m for m in read_jsonl(matrix.state / "mismatches.jsonl") if m["first"]["id"] in ids]
    if mism:
        notes.append(f"{len(mism)} TRACE MISMATCHES (mismatches.jsonl)")
    fails = {f["id"] for f in read_jsonl(matrix.state / "failures.jsonl")} & ids
    if fails:
        notes.append(f"{len(fails)} jobs failed (failures.jsonl)")
    if missing:
        notes.append(f"{missing} missing")
    print("\n" + "; ".join(notes))


def testbed_report(matrix: Matrix) -> None:
    """Where a testbed matrix's runs are (the module docs): each farm run
    holding its runs' tables, the lake's experiment farm/RUN once pulled
    and indexed, with how many of the matrix's jobs it ran; and how many
    runs have no tables (a matrix without TABLES_BIN), their out dirs
    alone."""
    ids = {j.id for j in matrix.jobs()}
    recs = read_jsonl(matrix.state / "rows.jsonl")
    # A job's first row: a testbed job is done by a row of its id.
    first: dict[str, dict] = {}
    for r in recs:
        if r["id"] in ids:
            first.setdefault(r["id"], r)
    stale = len({r["id"] for r in recs} - ids)
    # A stored run's source, farm/<run>/<host>/<seq>, names its farm run.
    runs = collections.Counter(r["src"].split("/")[1] for r in first.values() if r.get("src"))
    for run, n in sorted(runs.items()):
        print(f"farm/{run}: {n} runs, in the lake once `python3 hack/sim-db/simdb.py pull --run {run}` and "
              "`simdb.py index` take them in")
    bare = sum(1 for r in first.values() if not r.get("src"))
    if bare:
        print(f"{bare} runs without tables (no TABLES_BIN), their out dirs alone: {matrix.state / 'runs'}")
    report_notes(matrix, ids, first, stale)


# --- spend --------------------------------------------------------------


LOG_LINE = re.compile(r"\[(\d\d):(\d\d):(\d\d)\] (.*)")
LOG_DATE = re.compile(r"(\d{4}-\d\d-\d\d)(?: \S+)?")
LOG_MATRIX = re.compile(r"(\S+): \d+ jobs over ")
LOG_RUN = re.compile(r"(\S+): \d+ jobs, \d+ of them in more than one matrix")
LOG_LAUNCH = re.compile(r"launched (i-[0-9a-f]+): ")
LOG_STATUS_COST = re.compile(r"; \$(\d+\.\d+)(?:, about .*)?$")
LOG_RUN_COST = re.compile(r"\d+ jobs in [\d.]+ min on \d+ instances .*?: \$(\d+\.\d+)")
# A costs.jsonl line is a logged run's if that run, of the same name, ends
# this close to its time.
SPEND_MATCH_S = 300


@dataclasses.dataclass
class Spent:
    """A run's spend: its running cost at seconds since its start, from $0
    then and never falling."""

    name: str
    start: datetime.datetime | None  # None: undated
    points: list[tuple[float, float]]
    secs: float  # its start to its last line
    instances: int
    logs: int  # the farm.log files it's in; 0 for costs.jsonl's
    # Its first line's time of day, and its launches (seconds since its
    # start, instance id): what dates it by rows.
    tod: int = 0
    launches: list[tuple[float, str]] = dataclasses.field(default_factory=list)
    # When a log it ends was last written, the earliest such log's: when it
    # ended, give or take a write.
    ended_at: float | None = None
    # A testbed run's, and the bytes of the out dirs it fetched here
    # (egress; None: unknown, as for a run whose costs.jsonl line records
    # none or that has no line).
    testbed: bool = False
    egress_bytes: int | None = None

    @property
    def egress_usd(self) -> float | None:
        return None if self.egress_bytes is None else self.egress_bytes / GB * EGRESS_USD_PER_GB

    @property
    def cost(self) -> float:
        return self.points[-1][1]

    @property
    def end(self) -> datetime.datetime:
        return self.start + datetime.timedelta(seconds=self.secs)

    @property
    def source(self) -> str:
        return "farm.log" if self.logs else "costs.jsonl"


def log_spends(farm: Path) -> list[Spent]:
    """The runs that spent something in the matrices' farm.log files, each
    once (every matrix of a run logs all of it). A run starts at its date
    line, or in a log without one at its first matrix's "jobs over" line,
    and is named by its run's line (several matrices) or its matrix; a
    line's time of day that goes back more than an hour has passed
    midnight."""
    runs: dict[tuple, Spent] = {}
    for path in sorted(farm.glob("*/farm.log")):
        lines = []
        for raw in path.read_text(errors="replace").splitlines():
            if m := LOG_LINE.fullmatch(raw):
                lines.append((int(m[1]) * 3600 + int(m[2]) * 60 + int(m[3]), m[4]))
        heads = [
            i for i, (_, msg) in enumerate(lines)
            if LOG_DATE.fullmatch(msg) or LOG_MATRIX.match(msg) and not (
                i and (LOG_DATE.fullmatch(lines[i - 1][1]) or LOG_MATRIX.match(lines[i - 1][1])))
        ]
        mtime = path.stat().st_mtime
        for a, b in zip(heads, heads[1:] + [len(lines)]):
            seg = lines[a:b]
            offs, at, prev = [], 0, seg[0][0]
            for t, _ in seg:
                d = t - prev
                at += d + 86400 if d < -3600 else max(d, 0)
                offs.append(at)
                prev = t
            launches = [(float(s), m[1]) for s, (_, msg) in zip(offs, seg) if (m := LOG_LAUNCH.match(msg))]
            key = (seg[0], tuple(i for _, i in launches))
            last = b == len(lines)
            if key in runs:
                runs[key].logs += 1
                if last:
                    runs[key].ended_at = min(runs[key].ended_at or mtime, mtime)
                continue
            points, cost = [(0.0, 0.0)], 0.0
            for s, (_, msg) in zip(offs, seg):
                if m := LOG_STATUS_COST.search(msg) or LOG_RUN_COST.match(msg):
                    cost = max(cost, float(m[1]))
                    points.append((float(s), cost))
            if not cost:
                continue
            name = next((m[1] for _, msg in seg if (m := LOG_RUN.match(msg))), None) or next(
                (m[1] for _, msg in seg if (m := LOG_MATRIX.match(msg))), path.parent.name)
            start = None
            if d := LOG_DATE.fullmatch(seg[0][1]):
                t = seg[0][0]
                start = datetime.datetime.combine(
                    datetime.date.fromisoformat(d[1]), datetime.time(t // 3600, t // 60 % 60, t % 60)
                ).astimezone()
            runs[key] = Spent(name, start, points, float(offs[-1]), len(launches), 1, seg[0][0], launches,
                              mtime if last else None)
    return list(runs.values())


def date_by_rows(farm: Path, runs: list[Spent]) -> None:
    """Dates the runs without a date line by the first row one of their
    instances wrote: that instance's launch, at its time of day in the log,
    on the latest local date not after the row."""
    undated = [r for r in runs if r.start is None and r.launches]
    hosts = {i for r in undated for _, i in r.launches}
    if not hosts:
        return
    first: dict[str, str] = {}
    for path in [*farm.glob("*/rows.jsonl"), *farm.glob(f"*/{INDEX}")]:
        with path.open("rb") as f:
            for line in f:
                rec = row_head(line) or {}
                h, at = rec.get("host"), rec.get("at")
                if h in hosts and at and (h not in first or at < first[h]):
                    first[h] = at
    for r in undated:
        got = next(((s, first[i]) for s, i in r.launches if i in first), None)
        if got is None:
            continue
        s, at = got
        row = datetime.datetime.fromtimestamp(datetime.datetime.fromisoformat(at).timestamp())
        t = int(r.tod + s) % 86400
        launch = row.replace(hour=t // 3600, minute=t // 60 % 60, second=t % 60, microsecond=0)
        if launch > row:
            launch -= datetime.timedelta(days=1)
        r.start = (launch - datetime.timedelta(seconds=s)).astimezone()


def date_by_costs(farm: Path, runs: list[Spent]) -> None:
    """Dates the runs still undated (test matrices keep an index now, and
    the old rows that dated them are gone) by their ends: of a run's name,
    the costs.jsonl line whose wall is closest to the log's, else the last
    write of a log the run ends; its first line's time of day on the latest
    date that fits."""
    costs = collections.defaultdict(list)
    for c in read_jsonl(farm / "costs.jsonl"):
        costs[c["run"]].append(c)
    for r in runs:
        if r.start is not None:
            continue
        if costs.get(r.name):
            c = min(costs[r.name], key=lambda c: abs(float(c.get("wall_s") or 0) - r.secs))
            end = datetime.datetime.fromisoformat(c["at"]).astimezone()
        elif r.ended_at is not None:
            end = datetime.datetime.fromtimestamp(r.ended_at).astimezone()
        else:
            continue
        guess = end - datetime.timedelta(seconds=r.secs)
        start = guess.replace(hour=r.tod // 3600, minute=r.tod // 60 % 60, second=r.tod % 60, microsecond=0)
        if start > guess + datetime.timedelta(hours=12):
            start -= datetime.timedelta(days=1)
        elif start < guess - datetime.timedelta(hours=12):
            start += datetime.timedelta(days=1)
        r.start = start


def costs_spends(farm: Path, runs: list[Spent]) -> list[Spent]:
    """The runs costs.jsonl lists that no dated log holds (their matrices'
    state is gone), each spending evenly from its first launch to its end."""
    out = []
    for c in read_jsonl(farm / "costs.jsonl"):
        end = datetime.datetime.fromisoformat(c["at"]).astimezone()
        if any(r.name == c["run"] and r.start and abs((r.end - end).total_seconds()) < SPEND_MATCH_S
               for r in runs):
            continue
        wall = float(c.get("wall_s") or 0)
        start = end - datetime.timedelta(seconds=wall)
        out.append(Spent(c["run"], start, [(0.0, 0.0), (wall, float(c["cost"]))], wall, c.get("instances", 0), 0,
                         testbed=c.get("kind") == "testbed", egress_bytes=c.get("fetch_bytes")))
    return out


def egress_of(farm: Path, runs: list[Spent]) -> None:
    """Marks the logs' testbed runs and their egress: a run's costs.jsonl
    line (of its name, ending within SPEND_MATCH_S of it) says its kind
    and the bytes it fetched (`fetch_bytes`); a run without a line is a
    testbed run if a matrix of its name keeps testbed rows. A testbed run
    whose line records no bytes, or that has no line, has unknown egress:
    the out dirs here are extracted, larger than the tarballs that came by
    what gzip took, so they can't stand in."""
    costs = collections.defaultdict(list)
    for c in read_jsonl(farm / "costs.jsonl"):
        costs[c["run"]].append(c)
    for r in runs:
        if not r.logs or r.start is None:
            continue
        c = min(costs.get(r.name, []), default=None,
                key=lambda c: abs((datetime.datetime.fromisoformat(c["at"]) - r.end).total_seconds()))
        if c is not None and abs((datetime.datetime.fromisoformat(c["at"]) - r.end).total_seconds()) < SPEND_MATCH_S:
            r.testbed, r.egress_bytes = c.get("kind") == "testbed", c.get("fetch_bytes")
        else:
            r.testbed = any(next(iter(read_jsonl(farm / m / "rows.jsonl")), {}).get("kind") == "testbed"
                            for m in r.name.split("+") if (farm / m / "rows.jsonl").is_file())


def run_label(name: str) -> str:
    """A run's name as a table shows it: past three matrices, the first
    and how many more, as a name past EC2's tag limit is."""
    names = name.split("+")
    return f"{names[0]}+{len(names) - 1}more" if len(names) > 3 else name


def spend(farm: Path, csv_dir: Path | None) -> int:
    runs = log_spends(farm)
    date_by_rows(farm, runs)
    date_by_costs(farm, runs)
    runs += costs_spends(farm, runs)
    egress_of(farm, runs)
    undated = [r for r in runs if r.start is None]
    runs = sorted((r for r in runs if r.start is not None), key=lambda r: r.start)
    # S3, from its ledger: each run's requests and bytes, on the day of each
    # line.
    uses = s3_uses()
    s3_days: dict[datetime.date, float] = collections.defaultdict(float)
    s3_runs: dict[str, S3Use] = collections.defaultdict(S3Use)
    for name, lines in uses.items():
        for at, use in lines:
            s3_days[at.date()] += use.cost()
            s3_runs[name].add(use)
    if not runs and not uses:
        print("no run has spent anything")
        return 0
    # What each run spent each local day, by its index.
    days: dict[datetime.date, dict[int, float]] = collections.defaultdict(lambda: collections.defaultdict(float))
    for n, r in enumerate(runs):
        prev = 0.0
        for s, c in r.points:
            days[(r.start + datetime.timedelta(seconds=s)).astimezone().date()][n] += c - prev
            prev = c
    # Each testbed run's egress on the local day it ended, and the days a
    # testbed run of unknown egress ended ("?").
    out_days: dict[datetime.date, float] = collections.defaultdict(float)
    unknown_days = set()
    for r in runs:
        if r.testbed and r.egress_bytes is None:
            unknown_days.add(r.end.astimezone().date())
        elif r.testbed:
            out_days[r.end.astimezone().date()] += r.egress_usd
    print(f"{'day':10}  {'spend':>8}  {'S3':>8}  {'egress':>8}  {'runs':>4}  costliest run that day")
    day = min([*days, *s3_days])
    while day <= max([*days, *s3_days]):
        by = days.get(day, {})
        # A day of testbed runs of unknown egress alone: "?", not $0.00.
        out = ("?" if day not in out_days else f"${out_days[day]:.2f}?") if day in unknown_days \
            else f"${out_days.get(day, 0.0):.2f}"
        line = (f"{day}  {f'${sum(by.values()):.2f}':>8}  {f'${s3_days.get(day, 0.0):.2f}':>8}  {out:>8}"
                f"  {len(by):4}")
        if by:
            n = max(by, key=by.get)
            line += f"  {run_label(runs[n].name)} ${by[n]:.2f}"
        print(line)
        day += datetime.timedelta(days=1)
    total = S3Use()
    for use in s3_runs.values():
        total.add(use)
    known = [r for r in runs if r.testbed and r.egress_bytes is not None]
    unknown = [r for r in runs if r.testbed and r.egress_bytes is None]
    out_gb = sum(r.egress_bytes for r in known) / GB
    note = (f"{len(runs)} runs, ${sum(r.cost for r in runs):.2f} on EC2, ${total.cost():.4f} on S3 and "
            f"${out_gb * EGRESS_USD_PER_GB:.2f} of testbed egress ({out_gb:.1f} GB fetched by {len(known)} runs"
            + (f"; {len(unknown)} testbed runs' bytes unknown, uncounted (?)" if unknown else "")
            + "; no free tier deducted) (farm.py's estimates, not billed amounts)")
    if undated:
        note += (f"; {len(undated)} undated left out, ${sum(r.cost for r in undated):.2f}: "
                 + ", ".join(run_label(r.name) for r in undated))
    print(note)
    if total:
        print(f"S3 over {len(s3_runs)} runs, {total.text()}")
    if csv_dir is not None:
        csv_dir.mkdir(parents=True, exist_ok=True)

        def utc(d: datetime.datetime) -> str:
            return d.astimezone(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")

        with (csv_dir / "runs.csv").open("w", newline="") as f, (csv_dir / "steps.csv").open("w", newline="") as g:
            rw, sw = csv.writer(f, lineterminator="\n"), csv.writer(g, lineterminator="\n")
            rw.writerow(["run_id", "run", "start", "end", "cost_usd", "instances", "matrices", "logged_in",
                         "s3_usd", "s3_tier1", "s3_tier2", "s3_cross_region_bytes", "s3_internet_bytes",
                         "egress_bytes", "egress_usd"])
            sw.writerow(["run_id", "t", "run_cost_usd"])
            # A run's S3 is its name's, every attempt's: on its last row.
            last = {r.name: n for n, r in enumerate(runs, 1)}
            for n, r in enumerate(runs, 1):
                rid = f"r{n:03d}"
                u = s3_runs.get(r.name, S3Use()) if last[r.name] == n else S3Use()
                rw.writerow([rid, r.name, utc(r.start), utc(r.end), f"{r.cost:.4f}", r.instances, r.logs or "",
                             r.source, f"{u.cost():.4f}", sum(u.tier1.values()), sum(u.tier2.values()), u.cross(),
                             u.down["internet"], *(("", "") if r.testbed and r.egress_bytes is None else
                                                    (r.egress_bytes or 0, f"{r.egress_usd or 0.0:.4f}"))])
                for s, c in r.points:
                    sw.writerow([rid, utc(r.start + datetime.timedelta(seconds=s)), f"{c:.4f}"])
        print(f"wrote {csv_dir / 'runs.csv'} and {csv_dir / 'steps.csv'}")
    return 0


# --- live runs and stop -------------------------------------------------

# The runs' locks, FARM/live/<run>.pid, apart from their state: `run` holds
# its run's for its process's life and writes who holds it there
# (hold_run), so a run's state dirs appear only once its builds are done,
# as simlab.suite.farm_started reads them.
LIVE = "live"
# How long a run waits on its held lock before it refuses: a probe (held)
# takes the lock for an instant, as does a holder's first write.
LOCK_WAIT_S = 1.0
STOP_POLL_S = 0.5
LOG_RECLAIM = re.compile(r"leaving \d+ interrupted instances for AWS to reclaim: (.+)$")


def proc_start(pid: int) -> int | None:
    """When process `pid` started, in clock ticks after boot (/proc's stat,
    its 22nd field): a later process given the same PID has another."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    # The command's name, the 2nd field, is in parentheses and may hold any
    # character.
    return int(stat[stat.rindex(")") + 2:].split()[19])


def proc_argv(pid: int) -> list[str]:
    try:
        raw = Path(f"/proc/{pid}/cmdline").read_bytes()
    except OSError:
        return []
    return raw.decode(errors="replace").split("\0")[:-1]


def is_farm_run(argv: list[str]) -> bool:
    """Whether a command line is a farm.py run's, whichever python runs it
    (a venv's is `python`)."""
    return any(Path(a).name == "farm.py" and argv[i + 1:i + 2] == ["run"] for i, a in enumerate(argv))


def lock_path(name: str) -> Path:
    return FARM / LIVE / f"{name}.pid"


def hold_run(name: str, matrices: list[str]) -> int:
    """Takes run `name`'s lock, an exclusive flock of FARM/live/<run>.pid,
    for the life of this process (the fd it returns stays open), and writes
    there who holds it: the run, its matrices, this process's PID, start
    time, command line and checkout, and when. Children don't inherit the fd
    (os.open's aren't inheritable), so a worker or an SSH master left behind
    doesn't keep a run live. The file is written in place, never replaced: a
    lock is an inode's. It stays once the process exits, a run that ended
    (held: no process holds it): unlinked, a run that opened it just before
    would lock the old inode while the next to open the path locked a new
    one, both live. Exits naming the holder when another process holds the
    lock."""
    path = lock_path(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_RDWR | os.O_CREAT, 0o644)
    deadline = time.monotonic() + LOCK_WAIT_S
    while True:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            break
        except BlockingIOError:
            if time.monotonic() >= deadline:
                os.close(fd)
                sys.exit(f"{name} is live, and runs once at a time: {holder(path).line()}")
            time.sleep(0.05)
    pid = os.getpid()
    rec = {"run": name, "matrices": matrices, "pid": pid, "start": proc_start(pid),
           "started": time.strftime("%Y-%m-%d %H:%M:%S %Z"), "argv": proc_argv(pid) or [sys.executable, *sys.argv],
           "checkout": str(ROOT)}
    os.ftruncate(fd, 0)
    os.pwrite(fd, (json.dumps(rec) + "\n").encode(), 0)
    os.fsync(fd)
    return fd


def held(path: Path) -> bool:
    """Whether a process holds the lock at `path`: tried without waiting,
    and let go at once when free. The probe's lock is shared, so probes
    leave one another be."""
    try:
        fd = os.open(path, os.O_RDONLY)
    except OSError:
        return False
    try:
        fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        return True
    finally:
        os.close(fd)
    return False


@dataclasses.dataclass
class Live:
    """A live run: a process holds its lock, and its lock file says which."""
    name: str
    lock: Path
    pid: int | None
    start: int | None
    started: str
    argv: list[str]
    checkout: str
    matrices: list[str]

    def mismatch(self) -> str | None:
        """Why the file's PID isn't the farm.py run that took the lock, or
        None when it is: alive, started when the file says, and running
        farm.py run."""
        if not isinstance(self.pid, int):
            return "its lock file names no process"
        start = proc_start(self.pid)
        if start is None:
            return f"PID {self.pid} isn't running"
        if start != self.start:
            return f"PID {self.pid} started at another time than the run's process: another process, given its PID"
        argv = proc_argv(self.pid)
        if not is_farm_run(argv):
            return f"PID {self.pid} isn't a farm.py run: {shlex.join(argv)}"
        return None

    def line(self) -> str:
        why = self.mismatch()
        return f"{self.name}  pid {self.pid}  started {self.started}  from {self.checkout}" + (
            f"  ({why})" if why else "")


def holder(path: Path) -> Live:
    """Who holds the lock at `path`, as its file says. A holder writes the
    file once it has the lock: one empty or partial is read again, for
    LOCK_WAIT_S at most."""
    deadline = time.monotonic() + LOCK_WAIT_S
    while True:
        try:
            rec = json.loads(path.read_text())
            if isinstance(rec, dict):
                break
        except (OSError, ValueError):
            pass
        if time.monotonic() >= deadline:
            rec = {}
            break
        time.sleep(0.05)
    name = rec.get("run") or path.name.removesuffix(".pid")
    return Live(name, path, rec.get("pid"), rec.get("start"), rec.get("started", "?"), rec.get("argv", []),
                rec.get("checkout", "?"), rec.get("matrices") or run_matrices(name) or name.split("+"))


def live_runs() -> list[Live]:
    """The runs whose lock a process holds, by name. A lock file no process
    holds is a run that ended, whatever PID it names."""
    return [holder(p) for p in sorted((FARM / LIVE).glob("*.pid")) if held(p)]


def live_of(target: str, runs: list[Live]) -> list[Live]:
    """The runs that are `target`, a run's name, or include it, a matrix
    (its path or its name)."""
    name = Path(target).stem if target.endswith(".toml") or "/" in target else target
    return [r for r in runs if name == r.name or name in r.matrices]


def say_live(runs: list[Live], of: str | None = None) -> None:
    if not runs:
        print("no live runs" if of is None else f"no live run includes {of}")
        return
    print("live runs:" if of is None else f"live runs that include {of}:")
    for r in runs:
        print(f"  {r.line()}")


def stop(target: str, regions, wait: bool = True) -> int:
    """`stop`: sends the one live run that is `target` or includes it one
    SIGINT, then (with `wait`) prints its log until its lock is let go, and
    lists the instances still tagged with its name (left_over). Signals
    nothing when no live run matches (1) or several do (2), or when the
    lock's PID isn't the run that took it (1). `regions()` gives the regions
    to look in besides every region the farm has launched in."""
    runs = live_of(target, live_runs())
    if not runs:
        print(f"no live run is or includes {target}")
        return 1
    if len(runs) > 1:
        print(f"{len(runs)} live runs include {target}; stopping none. Name the run to stop:")
        for r in runs:
            print(f"  {r.line()}")
        return 2
    r = runs[0]
    why = r.mismatch()
    if why:
        print(f"{r.name}: not signalled: {why}")
        return 1
    log_file = FARM / r.matrices[0] / "farm.log"
    seen = log_file.stat().st_size if log_file.exists() else 0
    os.kill(r.pid, signal.SIGINT)
    print(f"{r.name}: sent SIGINT to farm.py run {r.pid} (started {r.started}, from {r.checkout})", flush=True)
    if not wait:
        print(f"{r.name}: not waiting; its cleanup goes on, and `farm.py status` lists it while it's live")
        return 0
    print(f"{r.name}: waiting while it cleans up; its log ({log_file}):", flush=True)
    lines: list[str] = []
    part = b""

    def follow(end: bool = False) -> None:
        nonlocal seen, part
        try:
            with log_file.open("rb") as f:
                f.seek(seen)
                got = f.read()
        except OSError:
            got = b""
        seen += len(got)
        *done, part = (part + got).split(b"\n")
        if end and part:
            done, part = [*done, part], b""
        for line in done:
            lines.append(line.decode(errors="replace"))
            print(lines[-1], flush=True)

    try:
        while held(r.lock):
            follow()
            time.sleep(STOP_POLL_S)
    except KeyboardInterrupt:
        print(f"\n{r.name}: no longer waiting; its cleanup goes on")
        return 130
    follow(end=True)
    print(f"{r.name}: exited")
    return left_over(r, lines, regions)


def left_over(r: Live, lines: list[str], regions) -> int:
    """After run `r` exited: the instances still tagged with its exact name,
    and the command that terminates them (3), those its log left for AWS to
    reclaim marked."""
    if "--local" in r.argv:
        print("a --local run launches no instances")
        return 0
    cmd = f"python3 hack/sim-farm/farm.py down --run {shlex.quote(r.name)}"
    reclaiming = {i.strip() for m in map(LOG_RECLAIM.search, lines) if m for i in m.group(1).split(",")}
    up, failed = [], False
    for reg, got in in_regions(lambda reg: farm_instances(reg, r.name), sweep_regions(regions())).items():
        if isinstance(got, BaseException):
            print(f"{reg}: CAN'T LIST instances: {got}")
            failed = True
            continue
        up += [(reg, i) for i in got if tag_of(i, TAG) == r.name and i["State"]["Name"] != "shutting-down"]
    for reg, i in up:
        print(f"  {i['InstanceId']}  {reg}  {i['State']['Name']}"
              + ("  interrupted: AWS reclaims it" if i["InstanceId"] in reclaiming else ""))
    others = [i for _, i in up if i["InstanceId"] not in reclaiming]
    if others:
        kept = " (kept by --keep for a rerun to adopt)" if "--keep" in r.argv else ""
        print(f"{len(others)} instances tagged {r.name} are left{kept}: `{cmd}` terminates them"
              + (", the interrupted ones too" if len(others) < len(up) else ""))
        return 3
    if up:
        print(f"AWS reclaims them (unbilled in their first hour); `{cmd}` terminates any still up in "
              f"{RECLAIM_GRACE // 60} minutes")
    if failed:
        print(f"`{cmd}` terminates any left where they couldn't be listed")
        return 3
    if not up:
        print(f"no instance tagged {r.name} is left")
    return 0


# --- status and down ----------------------------------------------------


def matrix_at(arg: str) -> Matrix:
    path = Path(arg)
    return Matrix(arg if path.exists() else str(HERE / "matrices" / f"{arg}.toml"))


def sweep_regions(regions: list[str]) -> list[str]:
    """The regions status and down look in: the configured ones, and every
    one the farm has launched in."""
    return sorted(set(regions) | recorded_regions())


def status(arg: str | None, regions: list[str]) -> int:
    m = matrix_at(arg) if arg else None
    runs = live_runs()
    say_live(live_of(m.name, runs) if m else runs, m.name if m else None)
    now = time.time()
    failed = 0
    for r, got in in_regions(lambda r: farm_instances(r, None), sweep_regions(regions)).items():
        if isinstance(got, BaseException):
            print(f"{r}: CAN'T LIST instances: {got}")
            failed += 1
            continue
        for i in got:
            if m and not in_run(i, m.name):
                continue
            launched = datetime.datetime.fromisoformat(i["LaunchTime"]).timestamp()
            print(
                f"{i['InstanceId']}  {tag_of(i, TAG):20} {i['InstanceType']:14} "
                f"{i['Placement']['AvailabilityZone']:14} {i['State']['Name']:13} "
                f"up {(now - launched) / 60:5.0f} min  {i.get('PublicIpAddress', '-')}"
            )
    if m:
        m.resolve()
        ids = {j.id for j in m.jobs()}
        have = {r["id"] for r in read_jsonl(m.state / ("rows.jsonl" if m.kind == "testbed" else INDEX))} & ids
        print(f"{m.name}: {len(have)}/{len(ids)} jobs have rows")
        for run in sorted(r for r in s3_uses() if m.name in r.split("+") or m.name in run_matrices(r)):
            print(f"{run_label(run)}: S3 {s3_total(run).text()}")
    return 1 if failed else 0


def down(name: str | None, regions: list[str], exact: bool = False) -> int:
    """Terminates the farm's instances: every run's, those of every run that
    includes matrix `name`, or (exact) those of the run named `name`."""
    def one(r: str) -> int:
        ids = [
            i["InstanceId"] for i in farm_instances(r, name if exact else None)
            if i["State"]["Name"] != "shutting-down"
            and (name is None or (tag_of(i, TAG) == name if exact else in_run(i, name)))
        ]
        terminate(r, ids)
        return len(ids)

    failed = 0
    for r, got in in_regions(one, sweep_regions(regions)).items():
        if isinstance(got, BaseException):
            print(f"{r}: FAILED: {got}")
            failed += 1
        else:
            print(f"{r}: " + (f"terminating {got} instances" if got else "no instances"))
    return 1 if failed else 0


def config() -> dict:
    """The config file's settings, with AWS's applied to this process's
    environment, where the aws CLI reads them."""
    if not CONFIG.exists():
        return {}
    cfg = tomllib.loads(CONFIG.read_text())
    unknown = set(cfg) - {"ssh_key", "aws_profile", "aws_region", "aws_regions", "s3_bucket", "s3_region", "run"}
    if unknown:
        sys.exit(f"{CONFIG}: unknown settings {sorted(unknown)}")
    if "aws_region" in cfg and "aws_regions" in cfg:
        sys.exit(f"{CONFIG}: aws_region or aws_regions, not both")
    if ("s3_bucket" in cfg) != ("s3_region" in cfg):
        sys.exit(f"{CONFIG}: s3_bucket and s3_region go together")
    if "aws_regions" in cfg:
        regions = cfg["aws_regions"]
        if not isinstance(regions, list) or not regions or not all(isinstance(r, str) and r for r in regions):
            sys.exit(f"{CONFIG}: aws_regions is a list of region names")
    if "aws_profile" in cfg:
        os.environ.setdefault("AWS_PROFILE", cfg["aws_profile"])
    if "aws_region" in cfg:
        os.environ.setdefault("AWS_REGION", cfg["aws_region"])
    return cfg


def regions_of(flag: str | None, cfg: dict) -> list[str]:
    """The regions a run launches in: --regions, the config's aws_regions,
    or the aws CLI's one region."""
    if flag:
        names = [r.strip() for r in flag.split(",") if r.strip()]
    elif "aws_regions" in cfg:
        names = list(cfg["aws_regions"])
    else:
        names = [cli_region()]
    return list(dict.fromkeys(names))


def main() -> int:
    cfg = config()
    p = argparse.ArgumentParser(
        description=__doc__.splitlines()[0], formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("matrices", nargs="+")
    # estimate takes run's options, and so its [run] defaults.
    defaults = cfg.get("run", {})
    for cmd in ("run", "estimate"):
        r = sub.add_parser(cmd)
        r.add_argument("matrices", nargs="+")
        r.add_argument("--max-vcpus", type=int)
        r.add_argument("--max-region-vcpus", type=int)
        r.add_argument("--regions", help="R1,R2,...: the regions to launch in")
        r.add_argument("--families", default=FAMILIES)
        r.add_argument("--max-instance-cores", type=int, default=64)
        r.add_argument("--work-per-boot", type=float, default=2)
        r.add_argument("--hours", type=float, default=6)
        r.add_argument("--verify", type=int, default=2)
        r.add_argument("--job-timeout", type=float, default=60, help="minutes")
        r.add_argument("--idle-minutes", type=float, default=15)
        r.add_argument("--keep", action="store_true")
        r.add_argument("--fresh", action="store_true",
                       help="take as done only the lines of the run's own matrices, none of another run's")
        r.add_argument("--local", action="store_true")
        r.add_argument("--slots", type=int)
        r.add_argument(
            "--ssh-key",
            default=os.environ.get("STRIMS_FARM_SSH_KEY") or cfg.get("ssh_key") or "~/.ssh/id_rsa",
        )
        r.add_argument("--s3-bucket", default=cfg.get("s3_bucket"),
                       help="the bucket instances fetch the binaries from, and put their data in")
        r.add_argument("--s3-region", default=cfg.get("s3_region"))
        r.add_argument("--rotate-mb", type=float, default=ROTATE_MB,
                       help="an instance's store flushes a generation this big")
        r.add_argument("--imds-url", help="--local: the instance metadata its worker polls for an "
                       "interruption notice (tests)")
        known = {a.dest for a in r._actions} - {"help", "matrices", "ssh_key", "regions", "s3_bucket", "s3_region",
                                                "imds_url"}
        if set(defaults) - known:
            sys.exit(f"{CONFIG}: unknown [run] settings {sorted(set(defaults) - known)}")
        r.set_defaults(**defaults)
        if cmd == "estimate":
            r.add_argument("--json", action="store_true",
                           help="print the estimate as JSON, its text and log on stderr")
    s = sub.add_parser("status", description="The farm's instances in every region, and the live runs; given a "
                       "matrix, those of the runs that include it, and its jobs with rows.")
    s.add_argument("matrix", nargs="?")
    s.add_argument("--regions")
    st = sub.add_parser(
        "stop", formatter_class=argparse.RawDescriptionHelpFormatter,
        description="Stops one live run: sends its farm.py run one SIGINT, and the run's own cleanup\n"
                    "flushes and terminates its instances. A run is live while its process holds its\n"
                    "lock, target/sim-farm/live/<run>.pid.",
        epilog="TARGET is a run's name, or a matrix (a path or a name) that one live run includes.\n"
               "stop signals nothing when no live run is or includes TARGET (exit 1), when several\n"
               "include it (exit 2; they're listed: name the run), or when the lock's PID isn't the\n"
               "farm.py run that took it (exit 1: a process given its PID since). It then prints the\n"
               "run's log until the run exits, and lists the instances still tagged with the run's\n"
               "name and the command that terminates them (exit 3 when any are left, else 0).",
    )
    st.add_argument("target", metavar="TARGET")
    st.add_argument("--no-wait", action="store_true", help="return once the signal is sent")
    st.add_argument("--regions", help="R1,R2,...: where to look for the run's instances, besides every region "
                    "the farm has launched in")
    d = sub.add_parser("down", description="Terminates the farm's instances: every run's, those of every run "
                       "that includes MATRIX, or with --run those of that run alone.")
    d.add_argument("matrix", nargs="?")
    d.add_argument("--run", help="the run's name: its instances alone, by their tag")
    d.add_argument("--regions")
    rp = sub.add_parser("report")
    rp.add_argument("matrix")
    rp.add_argument("--where", action="append", default=[])
    rp.add_argument("--group", type=lambda s: s.split(","))
    sp = sub.add_parser("spend")
    sp.add_argument("--csv", type=Path, metavar="DIR")
    args = p.parse_args()

    def name(m: str | None) -> str | None:
        return Path(m).stem if m else None

    if args.cmd == "build":
        for m in args.matrices:
            build(Matrix(m))
    elif args.cmd in ("run", "estimate"):
        if args.work_per_boot <= 0:
            sys.exit("--work-per-boot is more than 0")
        ms = [Matrix(m) for m in args.matrices]
        run_name(ms)  # its checks, before the builds
        if args.cmd == "estimate":
            # --json: the estimate alone on stdout, and what estimate prints
            # otherwise on stderr, the log's lines too.
            out = sys.stdout
            with contextlib.redirect_stdout(sys.stderr) if args.json else contextlib.nullcontext():
                args.regions = regions_of(args.regions, cfg)
                for m in ms:
                    m.resolve()
                est = Run(ms, args).estimate_only()
            if args.json:
                print(json.dumps(est), file=out)
            return 0
        hold_run(run_name(ms), [m.name for m in ms])  # held until the process exits
        # stop's SIGINT stops a run in its builds too, though the run started
        # where SIGINT is ignored (a non-interactive shell's background job),
        # which Python leaves be; Run.run installs its own before its setup.
        signal.signal(signal.SIGINT, signal.default_int_handler)
        try:
            if not args.local:
                args.regions = regions_of(args.regions, cfg)
            for m in ms:
                build(m)
            return Run(ms, args).run()
        except KeyboardInterrupt:
            print("interrupted before the run started a host: nothing to clean up", file=sys.stderr)
            return 130
    elif args.cmd == "status":
        return status(args.matrix, regions_of(args.regions, cfg))
    elif args.cmd == "stop":
        return stop(args.target, lambda: regions_of(args.regions, cfg), not args.no_wait)
    elif args.cmd == "down":
        if args.matrix and args.run:
            sys.exit("down takes a matrix or --run, not both")
        return down(args.run or name(args.matrix), regions_of(args.regions, cfg), exact=bool(args.run))
    elif args.cmd == "report":
        report(Matrix(args.matrix), args.where, args.group)
    elif args.cmd == "spend":
        return spend(FARM, args.csv)
    return 0


if __name__ == "__main__":
    sys.exit(main())
