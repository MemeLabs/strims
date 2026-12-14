# Tried and dropped

Ideas that were built, measured and lost, so they aren't retried by
accident. Retrying one is fine when it's deliberate, because the code it
depended on changed or there's a new angle on why it lost; then replace its
entry with the new result, or delete it if it wins.

An entry gives what was built, the mechanism that sank it and the numbers
that decided it, in a few lines, with the commit it was measured against
(or that recorded it) and its branch if one is kept. Ideas never built,
work in progress, what landed, run logs and per-cell tables don't belong
here. Delete an entry once the code it measured is gone. Keep the file
short enough to read in one sitting.

## Push trees

**A cancelled push as a late sample of its parent's delay.** (`lag-miss`,
against 4a0cd7db) A child's miss counted in its parent's `LagEwma` as a
sample at its deadline (the first miss after a hit; mean and deviation, not
the peak), so the estimate would stop seeing only the pushes that beat the
cancels. Every counted miss lengthens the parent's deadlines (star-7-10,
seed 26010: the median deadline at a miss went from 130 to 540 ms), and
where other holders answer quickly a tight deadline and a pull beat waiting
for the push. Robust tier, 32 seeds: collapsed 245 → 259, healthy stars'
lag p99 ×1.06–1.20 (star-7-10 ×1.20 [1.12, 1.29]), no gain anywhere.

**Cancelling a replaced parent's expected chunks at it.**
(`replaced-cancel`, against 4a0cd7db) A subscription remembered the parent
a switch replaced and the range it was still expected to push, and
cancelled there the chunks it missed. That removes the duplicates it aims
at (pulled, then pushed by the old parent: 534 → 103 on the super-peer
varying case, seed 4), but they are few: duplicates fell 0.6 % over the
robust tier. Most of a switch's duplicates are the old parent's queued
pushes of chunks the new parent pushes too, which STREAM_CANCEL leaves
queued; also cancelling the announced chunks from the new parent's start
(`replaced-cancel-ahead`) didn't reach them.

**Barring or probing holders nobody reports on.** (`announce-drop`,
`announce-probe`, `follower-probe`; recorded in 25ea2ed1) A holder whose
children aren't the seed's neighbours goes unjudged. Barring one after
15 s without a reporter, and probing the holders reports leave unjudged,
both barred honest holders without improving p99.

**Timing the seed's neighbours by a hold ledger.** (`seedtime-ledger`
613808fd, against 8a3b8ac1) Each report carried, per stream, the timed
chunks the reporter had announced to the seed since its last report and
how long their HAVEs waited between verification and write, which the
seed took off its HAVE lags so the hold could cover HAVEs to it. It tied
the DATA delays that landed (browsers 91 against 97 of 1024 collapsed;
216 against 225 of 1408 at 128 seeds on the cells that collapse) with
smaller reports (1.6 times base's bytes against 2.2), but a holder's own
HAVE timing still decided whether its children's miss reports counted:
one that delayed its HAVEs to the seed, or reported no wait, voided them
alone. Judging a reporter's first copies against the entry's own report
(8e35b2b6) failed `wan_webrtc_channels_hybrid` seed 5; sending HAVEs that
fill a hole at once under the hold (5c4ce7e1) failed `seed_outage_hybrid`
at 6 of 40 seeds against 4.

**Prompt HAVEs from only an unparented stream's three best candidates.**
(`TMP-pace` 7168e3bc, against 342b144d) A stream without an open parent
asked prompt HAVEs of its three lowest announcement lags, not of every
neighbour. Its graft reads lazy neighbours late, and they fail the
`ahead` test, so it chose among the prompt few: trees deepened and parent
changes doubled (cable-seed seed 1: 26 -> 58 a minute, packets back at
off's).

**Lazy HAVEs from the peers we push to.** (`TMP-pace` 019aab70) On TCP
their frames back carry the acknowledgements of our pushes. With the
reverse path quiet, each push burst's last segment waited for the 40 ms
delayed ACK: halve-7-20's lag p99 213 -> ~830 ms, star-7-20's p50
71 -> 118 ms.

**A lazy hold of 250 ms, and a prompt hold of 150 ms.** (`TMP-pace`
1d0693cd) Each failed a CI-range seed of the catch-up sweeps:
`wan_webrtc_channels_hybrid` seed 5 and `seed_outage_hybrid` seed 5.

**Shedding on push queue wait.** (recorded in d1552e65) It catches slow
parents sooner but hurts `sim_push_parent_dies` and sparse meshes.

**Copies to the fastest uplinks in alternating regions** (recorded in
298545b0) did no better than copies to the nearest neighbours on the
current paths.

**A first-wave copy waiting for a nearer recent asker.** (recorded in
d82c04df) It stopped the first wave's later copies from going to farther
neighbours without holders' shares, and cost 15–20 % of p99 with them.

**Dropping a cancelled stream's queued pushes at the old parent.**
(`queued-cancel-only`, `queued-cancel-from`, `queued-cancel`; against
bde51268) On STREAM_CANCEL the parent dropped at write time what it still
had queued of the stream for that child: all of it, only from a start
chunk the cancel named (the new parent's start after a switch, a wire
change), or every push of a stream the child no longer subscribes to. By
the time the cancel arrives the old parent's pushes are mostly below the
runner: in a 50-viewer cable-seed run the drop caught none of the ~620
pushes that came from former parents. Duplicates are about 1 % of chunks
received; the first two variants left them within ±2 % over the robust
and peers tiers, and the named start made wan-super-peer-varying's p99
×1.26 [1.01, 1.57] at 32 seeds. Dropping for every lost subscription cut
duplicates 3–6 %, but star-31-5 collapsed on 6 of 16 seeds against 2.

**Other prune backoffs.** (`prune-backoff5`, `prune-backoff-liar`, against
c72c399e) A parent that had pushed backed off 5 s at first instead of 2 s:
robust tier collapsed 192 against main's 186 at 32 seeds. Escalating only
a parent that pushed nothing, with a fixed 10 s for one that had pushed:
184 against 186, and the seed-starved cell's delivery 1.8 points lower.
Both kept most of the liar gain (honest p99 ×0.88 and ×0.87, against
×0.83 for 2 s).

**Deferring a push miss until its unit shows its count.** (`elide` 3974cf79
as PPSPP_X_DEFER, against ac965fa1; first built on `video/ppspp-sign-gated`)
A deadline that passed while a child held none of the chunk's unit, and no
peer had announced it or a later chunk of the unit, released the chunk to
pull unjudged; its miss counted once a chunk of the unit showed whether it
held data. The hold already covers it: a unit's data-less chunks are held
once any of its chunks arrives, within `DEADLINE_MAX` of the unit's first
announcement. At 32 seeds and u8,t300 it matched counting at the deadline
in all but two cells of `sign-confirm` (churn@1500v 8 against 11 of 32
collapsed, n.s.).

**A store rate of data alone for a stream signed early.** (`elide-c`
48a006aa) The hybrid's store rate left data-less chunks out, so a VBR
stream's quiet scenes opened subscriptions its loud ones couldn't carry:
`sign-sens` at u8,t300, 32 seeds, against the padding sent: 1500v:s1.2 lag
p99 x1.19-1.29 in the residential, overload and churn cells (first waves
x1.33-1.39, honest holders x1.19-1.30, liar grafts x1.35-1.64). Counting
them as stored brought those cells to x1.05-1.14.

**Freshness against a quiet stream's latest data.** (`elide-d` 6be4456e,
on `elide-c`) A peer's announcement lag stayed fresh within
`CANDIDATE_FRESHNESS` of the stream's latest data here, and a seed's check
judged a holder's pushes only when its streams had published since the
last, for the streams an early unit leaves without data for seconds. No
effect: against `elide-c` at 32 seeds, lag p99 x0.999 (`sign-confirm`) and
x1.006 (`sign-sens`).

**Probing a candidate parent before grafting.** (`peer-probe` 62b773fc,
2d032e59, against 574cb99f) A candidate was asked to open a stream only
after it answered our pulls quickly. A parentless stream pulls every fresh
chunk from its first announcer, the seed, so candidates seldom held a chunk
it lacked: probes starved, grafts stalled and swarms collapsed (the ppspp
sim's 100 viewers: lag p50 9.4 s). Probing with any stream the candidate
leads concluded, and strims-sim's 31-viewer lock-in gained (chains in
cycles 0.52 → 0.13), but each probing stream pulled from the seed (the
ppspp sim: seed answer share +0.15–0.37, timeouts ×5); 73 of the suite's
marks went worse, 19 better. It concerns `scheduler_push`'s graft.

**Spreading each copy's streams over holders.** (`scarce` 8784f59f,
`scarce-sp3` a7ddd706, against de5fac2e; strims-sim) As SplitStream's
source feeds each stripe's root, the adaptive seed gave every asking
neighbour a stream, with equal shares of streams per holder and holders per
stream. Behind a scarce seed a whole copy on one connection lags behind the
holder's own relaying, so the spread cured those stars (star-31-5 collapsed
0–7 of 16 against 16) and the robust tier collapsed 115–122 against 145,
but it spread where whole copies kept up too: robust's lag p99 ×1.01–1.11,
its ample and WAN cells' ×1.2–4.6, the peers tier's (both sims)
×1.20–1.22. Spilling (`scheduler_seed`) spreads only a single copy whose
holder's link reads behind.

**A flow seed's whole copies held through its budget's dips.** (against
f867c1f35; strims-sim's `wan_relay` at 250 and 280 Mbit/s, seeds 1-32) A
seed whose budget hovers near two copies drops the second on one dip, 16
closes at once, and its holders' pulls follow. Adding a copy only after 5 s
of budget for it: Dallas 250 stalls 2.21 -> 1.92 a minute [-1.87, +1.29],
collapses 5 -> 2 of 32 (p 0.43); Dallas 280 0.86 -> 0.50 [-1.00, +0.28].
Closing at most 4 slots a second: 3.31 and 1.38, within noise. On 8 seeds,
keeping the copy 3 s through a dip unless Severe, and capping answers at the
budget left for 3 s after the drop, each moved the collapses between seeds
(Dallas 250 means 0.97 -> 1.59 and 2.97).

**A flow seed probing across whole-copy gaps.** (against 6228ebb81 and
95441328a; strims-sim's robust tier under flow, seeds 2001-2032, and
`wan_relay`, seeds 1-32) Six seconds after a cut, raising the seed's ceiling
cap to its committed copies plus one caused a limit cycle on bound seeds:
stars, meshes and halvings oscillated ×1.4–5.2 and steady lag p99 rose
×1.1–2.1 (star-3-5 lag p99 ×1.79, mesh6-31-10 ×1.70), seed overhead up
0.5–1.9 % of uplink, while open-uplink WAN audiences gained
(wan-global-audience lag p50 ×0.68, wan-mobile-viewers ×0.58). Restricting
the whole-copy bridge to uncongested seeds with <5 ms shared queue (`×1.15`
every 5 s, capped at committed + 1.02 copies; against 95441328a) kept the WAN
gains (wan-global-audience p50 ×0.69, p99 ×0.86; wan-mobile-viewers p50
×0.62, p99 ×0.83) and halved regressions (31 better, 66 worse), but still
pushed bound seeds one copy too far (mesh6-31-10 p99 ×1.72, star-3-5 ×1.39 /
steady ×2.04, star-31-20 steady ×1.52 / osc ×3.67, New York 185 Mbit/s
`wan_relay` bad minutes at 4250 ms 0.111 -> 0.193).

## Upload meter

Relay readings other than the bound in `UploadInfo::relay_capacity`,
measured against 91ded310 (branch `thin`, switches in `STRIMS_X_METER`):

- **A bound only once a queue shows:** thin-15-10 still collapsed on 4 of 8
  seeds, against 2 with the bound from the start; relays take children
  for twice their uplinks before any queue shows. **Time with a queue
  below the runner counted as busy:** 8 of 8.
- **Clamping on the least latest excess across a relay's links**, to ignore
  per-connection window backlog and peers' queues: it loses the thin
  relay's own queue, and `collapse_thin_relays`, `collapse_pull_lock_in`
  and the residential varying WAN case fail.
- **A floor under every relay reading while no queue forms** (4 × 32 KB/s):
  a viewer in the residential varying WAN case missed 4,662 frames; on the
  busy-time reading alone, star-3-10's lag p99 went ×1.49.
- **The delivered rate under a standing queue, taken more carefully**
  (only while the links' latest round trips show the queue too, the largest
  of the last 2 s, or only while the node writes at least 90 % of what its
  links deliver): thin-15-10 stayed collapsed on 8 of 8 seeds. The largest
  of the last 2 s, retried for a seed whose reading fell to a third of its
  halved uplink (branch `drain-max`, on 2bcca388), didn't reach that dip,
  which was the busy time's reading while stale pushes were dropped:
  halve-7-10's lag p99 ×1.06 and halve-15-10's ×1.07 at 16 local seeds.

**Twice the rate below saturation, and holding a saturated reading.**
(branch `upload-meter`, recorded in d16a7b92 and de76f727) In a screen of
five uncapped cells, reading twice the rate below saturation made p99
55–64 % worse, relays declining everything; capping the reading at twice
the rate while busy shows no saturation, and sizing no first wave without
a known capacity, made 60 s runs worse. A saturation detector on the
queue delay did nothing alone; holding what it measured for the stream's
life cut p99 16 %, but only because no uplink in the sim changed.

**Other queue-delay samples.** (branch `queue-delay-source`, recorded in
bdd133a7) HAVE round trips and ACK one-way delays measured the queue no
better than pings did on a real link.

**A 16 KiB frame cap.** (`vnic-buf` edc45460's `STRIMS_EXP_FRAME`, against
de5fac2e; strims-sim's robust tier, 16 seeds) node-core's `PPSPP_FRAME` at
16 KiB in place of 8 collapsed 140 runs against 8 KiB's 127 and no cap's
139, at much the same lag p99 (×0.859 against ×0.865); halve-31-20 went
4 → 10, and 6 → 14 of 24 at more seeds. A frame below the runner can't be
dropped at its deadline, and a falling uplink drains it before anything
new.

**The seed's budget on the relay bound.** (branch `repair`: eaf110fc
against its parent 9755d210, on bde51268) The seed's budget took `relay_capacity` for the busy time's
twentyfold over-read, which leaves a 10 Mbit/s seed with 7 viewers seven
copies and no headroom when its uplink halves. Its own munro bursts show
its links a queue, so the bound held the reading near what it wrote and
the budget at one or two copies, and trees deepened: at 16 local seeds
star-3-10's lag p99 went ×2.06, halve-7-10 collapsed 12 times against 7
and halve-15-10 9 against 5; only halve-7-20 gained (×0.42).

**The seed window's test read below the runner.** (`seed-window-below`
ba47a6c1, against dee2b155) A holder's push wait added its link's queue
over the check (its least round trip over its smallest, spilling's reading)
to its wait in the runner, and the cut's saturation also read a latest
floor at `QUEUE_FORMED`. Trace-identical on star-15 seeds 1-4,
star-15-10-end-abrupt and collapse_slow_viewer: the queue below the runner
drains between munro bursts (a holder's least over a check stood p50 0-2
ms, p90 1-57 ms above its smallest), and when the uplink fills the 100 ms
access queue and TCP's loss response hold what stands to 14-60 ms, so no
check read a majority past `PUSH_WAIT_TARGET`. That wait sits mostly in the
access queue, in flight (star-15: 78 % of a byte's wait in the uplink
queue, 22 % unsent behind the window), where `tcpi_notsent_bytes` or a data
channel's `bufferedAmount` can't see it.

**Ending a seed window's doubling at the first queue that forms.**
(`seed-window-below` 1bec065d, on ba47a6c1) Once the budget was measured, a
latest floor at `QUEUE_FORMING` ended the window's doubling at its copies,
as HyStart ends a slow start, so the budget's growth fell to
`SEED_GROWTH`. It ended star-15's budget sawtooth (main's budget swung
16-465 slots, copies 1-8; here 17-102, copies 1-2), but held the budget
near what the seed wrote (`SEED_GROWTH` × `ALLOC_UTILIZATION` is 1.05),
1-2 copies where 70 % of the uplink pays for 2.7: at 4 local seeds
star-15-10-end-abrupt collapsed 1 → 4 of 4, and collapse_slow_viewer
failed 6 of 8 seeds against main's 3.

**A seed's budget from what its links delivered as a queue formed.**
(`seed-window-below`, local screens against ba47a6c1 and 1bec065d) The
links' summed delivery rates, taken while the latest floor stood (the
meter's drained reading at `QUEUE_FORMED`; or, once the window stopped
doubling, the budget's capacity at `QUEUE_FORMING`, growing by
`DRAIN_PROBE` a `DRAIN_PROBE_PERIOD` since), were to be what the uplink
carries. The floor reads the seed's own munro bursts, which its probes
ride, at a third to a half of its uplink (star-15: its uplink queue 0 ms at
p50, its viewers' echoes held 0 ms), so the rate then is what it wrote (405
against 404 kB/s, 439 against 438), not the 1.25 MB/s uplink. Without the
doubling's end the budget kept its sawtooth (p90 109/465/124/110 slots
against main's 211/465/130/159); with it, it sat at 1-2 copies, p50
20/16/40/16 slots against 1bec065d's 33/20/20/27.

**A burst drain rate from vnic's probes.** (`seed-window-below`, local
screen against 1bec065d) For each echo of a probe that waited, the bytes
the host wrote on every link in the probe's excess before it (or since its
previous probe on any link) over that excess, kept as a maximum over a
span, was to be the rate the uplink drains a burst at. vnic can't tell
which of those bytes are still ahead of the probe: the earlier burst in the
window drained, and other connections' bytes held behind their windows
leave after it. So the samples run high: star-15 seeds 1-4, probes that
waited 25-100 ms read 1.4 MB/s at p50 and 1.8-2.3 MB/s at p90 against the
1.2 MB/s its 10 Mbit/s uplink carries in payload, the maximum over 1 s
1.3-2.4 MB/s and over 10 s 1.5-2.8 MB/s; since the previous probe, 2.3-3.9
MB/s over 1 s.

**Delay-based AIMD on a seed's copies.** (`seed-window-below` bf92a4cd, on
1bec065d, against 7707b1e7) Past the doubling's end the window halved at a
latest floor of `QUEUE_FORMED`, held from `QUEUE_FORMING` and took a copy
per `WINDOW_PROBE` under it, and the budget was the copies' slots, with no
capacity read. At 32 seeds the peers tier collapsed 85 → 92 (lock-in
0 → 3, star-15-end-abrupt 5 → 10); robust 75 → 82, lag p99 ×1.016,
latency-step ×1.56 [1.32, 1.85] past its guardrail, halve-15-10 ×1.23,
halve-31-10 ×1.17, star-31-10 ×1.18, star-15-10-end-abrupt 5 → 10 (better:
halve-7-20 ×0.74, halve-31-20 ×0.87); browsers 123 → 108
(star-15-10-end-abrupt 29 → 10), but lag p99 ×1.058, with star-7-10 ×1.34,
halve-7-20 ×1.25, halve-15-10 ×1.62 and thin-15-10's delivery past their
guardrails. A path's latency step reads as a standing queue until its
10-minute base rolls over; a competing bulk upload holds the floor at 34-68
ms and the copies at one while it runs (star-15: lag p99 ×1.9 and ×3.5 at
two of four seeds), as a delay-based window yields to a loss-based one; and
a probe riding the HAVE frames sent with each munro waits behind its
pushes, so one 32 KiB munro through a 10 Mbit/s uplink (26 ms) reads past
`QUEUE_FORMED`, and such a seed holds one copy.

**Other bounds on an adaptive seed's window and budget.**
(`seed-headroom-exp` 396c689e and the knobs before it, against 53ca21bc;
strims-sim) Behind a 10 Mbit/s seed of a 3 Mbit/s stream with four viewers
in a full mesh, the window took a fourth copy while the busy time read
idle. Halving the window once most holders' links delivered under 90 % of
what was queued for them cured that case and collapsed 161 against 164 on
the robust tier at 32 seeds, but one connection can't carry a whole copy
of that stream, so the window swung between one copy and two and
`collapse_slow_viewer` failed at 6 of 8 seeds. A budget of at most twice
the most the seed wrote, ungated or gated on a 10 ms queue in the latest
round trips, kept star-3-10 at one copy (lag p99 ×1.44); today's
`UploadInfo::seed_capacity` allows four times until the window's first cut.

**Uplink trains.** (`meter-iterate-c52`'s final arm, on main from e0d4d33b
to f33d7247 behind `STRIMS_SIM_EXP=trains-seed`, kept as
`meter-c52-rebase`, whose TRIED holds its variants; measured on
d908ec35's sims and 4eea4259's testbed) A seed sent legs of filler between
two probes on its idle links (4 KiB on data channels, 12 KiB on stream
links), each timed by its receiver's reads to a 1 ms tick, and took the
⌊k/3⌋+1-th fastest link's as its known capacity. A leg shorter than its
uplink's shaper bucket leaves at the bucket's peak: with cable's
(`STRIMS_SIM_UPLINK_BURST=profiles`, 125 ms of the rate at a 100 Mbit/s
peak) TCP legs read a flat 98 Mbit/s (9.81× at 10 Mbit/s, 19.62× at 5,
so a halving never showed) and browser legs 32.8 Mbit/s, and on the
testbed's 3 KB tbf with Chromium and Firefox receivers they read 1.3-2.2×
at 10-20 Mbit/s; to read the sustained rate a leg must outlast the
bucket, on cable 125 ms at full rate, a quarter of the uplink or more as
filler, and seconds for PowerBoost's. A leg read in one piece counts one
tick, which caps a 4 KiB leg at 32.8 Mbit/s: every 50 Mbit/s run read
0.66. Beside a CUBIC upload the legs read 0.98-1.09 of the whole link,
3.5-5.8× what the competitor left (testbed, 20 Mbit/s).

**The seed's own pushes as packet trains.** (`meter-greenfield-e-ytf`, kept
as `meter-ytf-rebase` at efeeae09 on 2f2ffd6a, whose TRIED commits hold its
variants) A hybrid receiver ACKed the first and last DATA of each write
burst it read with their one-way delays, and a PONG carried its PING's, so
the seed read each burst as a train (its bytes over the time between the
two reads) and its links' trains together as a held reading whose peak it
kept; that fed its budget alone, its meter staying the busy time. The
comparison ran in sims without uplink buckets, which flattered the uplink
trains above. Against them (`meter-c52-rebase` 517b632e), over the 35
cells of the robust and browsers tiers whose seed isn't told its
capacity, at 32 seeds under the hostile mix, the seed budget's error was
0.33 on the robust tier and 0.31 on the browsers tier, against the uplink
trains' 0.165 and 0.198 (main: 0.74 and 0.77). The error is |log2| of the
reading over the uplink at p10, p50 and p90, averaged. Lag p99 and the
`wire` score were alike.

**Admitting by count until the uplink saturates.** (`idle-count`,
`idle-count-all`, against 5d81aaf6) An idle relay reads twenty times its
control traffic, short of one subscriber. Until its meter had seen
saturation (busy half the time, a standing queue, or the links' latest
excess at 25 ms), a node also took subscribers while its committed push
stayed within two past its upload rate: of its interior stream, or of any.
Since the relay floor the case is rare (star-15-10: 2 of 180 interior
decisions), and taking those children didn't help. At 32 fresh seeds the
robust tier collapsed 176 → 182 (interior) and 178 (any), the peers tier
67 → 71 and 77, and lag p99 stayed ×1.00. star-3-10, the cell it aimed
at, went ×1.13 [1.00, 1.27] with the interior stream alone.

**An idle relay admitting past its reading, on any stream.**
(`relay-probe-b`, `relay-clean` 6856940c; against de5fac2e, before the
relay bound) Until a queue had stood below the runner, a node whose busy
time read under `MIN_BUSY` and whose links showed no queue admitted up to
twice what it carried and `UNMEASURED_FANOUT` more, for the viewers a seed
sheds after its uplink halves. It took them (strims-sim's robust tier, 32
seeds: halve-7-20 collapsed 1 against 10, p=0.01), but relays took
children the seed could serve too, a hop more: a viewer of
`wan_super_peer_adaptive_uncapped_varying` missed 127 frames (seed 4) and
`collapse_pull_lock_in` failed. `RELAY_FLOOR` now gives an idle relay its
first children.

**A seed testing copies past its carried reading.**
(`seed-probe`, worktree-agent-ae35ddc2b9f53f273 d197b8717..ed2738e1b;
against 952a9bb16, with the carried meter) The seed grew its copies past
the budget's share of the carried reading while no holder fell behind,
one at a time, then doubling each 3 s read, settling at 0.7 of what its
links delivered. strims-sim's DEV-core cells (16, seeds 7001-7016),
against main's 25 collapses: the carried meter alone collapsed 18 (lag p99
x1.08); four probes 64, 40, 21 and 27 (x1.67, x1.48, x1.28, x1.65). Fast
growth overloaded seed-limited cells before a stop could act (5-6 copies
under a halving; star-15-10 at 10-11 copies over 6-9 holders), slow growth
left `SeedNoCopy` declines, and told the true capacity it added nothing to
main's controller told it (x0.77 against x0.73).

**A seed handing its first copies to waiting askers in a drawn order.**
(`seed-holders` 2715e1ded; against 1197e2327, with the carried meter) The
first wave ramped under any meter, gave each step's copies to the askers in
a drawn order rather than the first to ask, and held them `WINDOW_PROBE`.
thin-15-10 collapsed 9 of 16 against the carried meter's 6, its lag p50
doubled. What serves thin-15-10 is the copies held from the start, not who
holds them: about 5 copies to random viewers, defectors among them, reached
lag p99 3.6 s, 5 honest pinned ones 3.8 s.

**A seed's first wave ramping past its queue stop while its links
delivered more than the copies' data.** (`seed-wave` 06c636dc5; against
1197e2327) The wave rose from the carried meter's 1 copy to about 2.8 in
cells whose viewers start together, but thin-15-10 collapsed 8 of 16
(carried meter 6, main 2) and DEV-core 25 against 20. The stop it relaxed
was right: the seed's uplink is full from 0.1 s with answers to the viewers'
first pulls. Where viewers trickle in, the carried reading's budget, not
the first wave, holds the copies low from 5 s on.

**A slow link's data left out of the busy time by its round trips.**
(`own-queue` 29c6001c, `own-queue-v1` 1ec374e7 without its gate; against
e5962e82) A peer's data in the runner wasn't busy time while its link's
latest round trip stood 50 ms above the node's latest excess and the
links' recent round trips showed no queue on the uplink (under 25 ms). It
cured `collapse_slow_viewer` (the healthy viewers' p99 1.06–3.01 s →
0.25–0.33 s at seeds 1–8), but a link's round trip shows what it carries
as well as its path: each link that carries much waits behind its own
buffer at its share of the uplink, so under a full uplink those links
stand out from the ones that carry little, and TCP's sawtooth drains the
shared queue often enough to open the gate. It changed every run of the
scarce-seed stars, where no link is slow; at 32 seeds the robust tier
collapsed 162 → 195 (star-31-5 2 → 12, p=0.01), halve-7-20's lag p99 went
×1.26 and wan-super-peer's ×1.19, and the peers tier's ppspp cells tied
(×0.997). Without the gate, the seed behind a competing upload read busy
0.03–0.3 against 0.9–1.0 (`wan_residential_seed_adaptive_uncapped_varying`
lost 623 of v0's frames at seed 6); left out of the push-busy time too,
the holders' waits let `collapse_first_wave_overshoot`'s ramp open 6
copies where the uplink pays for 2; a gate on the latest excess closed at
every munro burst.

**A slow link's data left out of the busy time by the runner's counts.**
(`own-bytes` ae307728, against 7c37a448) A peer's data wasn't busy time
once it had been queued without a break for 1 s while a peer with nothing
queued took at least as many bytes over the meter's window. It cured
`collapse_slow_viewer` at seeds 1–7 (250–314 ms at p99; seed 8 1006 ms).
Without the 1 s, a burst's children drain one by one, each having taken as
much as the next, and 63 of 80 runs of the robust cells v4 lost changed.
With it, near a full uplink TCP holds far links back while near ones
drain, which reads the same: wan-super-peer's seed, sending 1.8–2.1 MB/s
of its 2.5 MB/s, left out far links' backlogs of 1–2.5 s at 90–220 KB/s
while a drained peer took 340 KB/s. At 32 seeds wan-super-peer's lag p99
went ×1.15 [1.10, 1.21] (parent changes ×1.15, startup p99 ×1.10) and
wan-residential-seed's ×1.07 [1.03, 1.12].

**Other ways to keep a slow link from reading as a busy uplink.**
(`slow-fix-exp` 9458d27b and the knobs before it; against b0ab696c) Fed to
each reader of the busy time alone, a busy time without the slow link's
data cured `collapse_slow_viewer` only through the seed's budget: through
shedding alone the healthy viewers lagged more (1.0–3.9 s at p99), and
relay admission and the window changed nothing. Barring a holder whose
pushes were overloaded, or whose link read behind and short of its
streams, while most holders kept up, didn't cure it alone (the budget
still fell on the slow viewer's answers), and beside the budget's rule it
raised collapses (32 local seeds: star-15-5 5 → 9, wan-super-peer-varying
4 → 8; with raw delivery rates the farm's robust tier collapsed
162 → 176). Shedding the children whose data waited longest first changed
nothing. A budget on the time pushes waited, not answers, cured nothing
and lost frames under a competing upload
(`wan_super_peer_adaptive_uncapped_varying` seed 4). As the test of a slow
link, its recent excess alone (≥ 50 ms) took healthy links at munro
bursts (wan-super-peer ×1.06), and raw delivery rates (under half the best
other link's) took far links that TCP holds back under a competing upload
(seed 4 again), which the window's base round trip corrects.

**Pushes held in the runner, each link given only 50 ms of its rate below
it.** (`runner-holds`, lane-b-hold 9a8d1d77a..0f2c5cd91; against 1197e2327)
Each link took at most 50 ms of its delivered rate (at least a frame) below
the runner, which held and ordered the rest. The push wait at start fell
from 235-283 ms to 20-30 ms and star-31-5's lag p99 from 4.4 s to 2.0 s, but
the busy time, read from the runner's queue, lost the uplink's: at steady
state a full uplink's queue sits in the links' flight (TCP's window, a
channel's), not in what the runner can hold. Counting a link at its cap as
busy over-read links held by their own window (cwnd 26-54 kB over a
10-14 kB cap); not counting it under-read every seed by .16-.45 (relays .24)
against the truth in 100 ms bins (DEV-core's 16 cells, seeds 7001-7003). No
signal the node has tracked the truth in every cell: the bytes below the
runner drained at each link's rate over-read where a link's own path or
window holds them (wan-mobile seed +.40, browsers' relays +.55); a standing
queue (the links' latest excess's low quantile at 10 ms or more) read in
on/off stretches, its 2 s error .09-.28, so the shed gate's 2 s window
crossed .9 two to three times as often as the truth's and thin-15-10
collapsed 16 of 16. Over four rules (16 seeds): with main's meter 17-40
collapses against 18, with the carried meter 26-31 against its 20, told the
capacity 12-18 against 12. A busy measure is judged by how often its 2 s
window reads .9 or more against the truth's, as well as by its bias.

**The uplink meter at every node, relays too.** (d91412567, on e986683ab)
One meter for every role: a relay's hold of the subscriptions it serves, never
cut, and several swarms' of what they pay for together. A relay hears of few
units, of the pace its parents feed it at and not its uplink's, so it reads the
hold, or uncut four times what it carried as a queue goes. Against the same
meter at the seed alone (19 cells, 16 seeds): honest viewers' rejections of
their requests ×1.3–3.9 in the honest stars, halvings and meshes; and
thin-15-10's relays, which read 1.25 of a full uplink at the median where the
busy time's read 0.91, took ×2.1 the subscriptions, with lag p99 ×1.83
[1.64, 2.05] and stalls of 4.25 s 0.29 → 2.62 a viewer-minute. It won lag p99
in halve-15-10 (×0.82 [0.69, 0.97]), halve-7-10 (×0.87) and star-31-10 (×0.90).
The arm also had the next entry's first wave, which alone is ×1.36 in thin-15-10
and ×0.85 in halve-15-10.

**A first wave bounded by the uplink meter before it shows the uplink, or by
nothing.** (on 85ac72947, uncommitted) Until units or a queue say, the meter
reads four times what the node carried over two seconds, most of them before it
had anything to send, or what its copies cost. As the bound of the ramp that
stops it at two copies where the rate over the busy time let it take four:
thin-15-10 lag p99 ×1.36 [1.20, 1.55] (16 seeds; halve-15-10 ×0.85 [0.76, 0.94]
with rejections ×1.40). Without a bound the wave opened two copies 33 ms into
the stream: star-31-5 browsers ×1.23 [0.94, 1.61] (8 seeds), 0 → 3 collapsed.
The bound that landed, the rate over the busy time until the meter shows the
uplink, was chosen among the three on those seeds; its own check on fresh ones
is in the commit that landed it.

**A blind seed's uplink meter, with the window alone to hold its copies.** (on
85ac72947, uncommitted) A seed whose links told its uplink meter nothing (no
levels, no report) had no reading, so no budget, and its window opened copies as
its pushes kept up, into a full uplink. Forced so, against the busy time's meter
(6 seeds, hostile off): lag p99 ×1.84 in star-15-10, ×5.7 in halve-15-10 (stalls
of 1.25 s 0 → 6.1 a viewer-minute), ×1.23 in star-31-5, the seed's mean copies
×1.8 to ×4. Such a seed has the busy time's now, run for run.

**1.5 times what was carried, past the cap after a cut.** (the uplink meter's
program driving a seed's budget, on 22d828bf3, uncommitted) Where a cut budget
read the hold it read net 1's larger of that and 1.5 times the carried, always
or only while nothing stood unsent for a second and no sensor was high. On a
100 Mbit/s seed whose audience grows or dips (6 strims-sim runs, seeds
4001-4003) either left five as they were, four of them at 1-2 copies where the
runner's meter had 10-15: one copy carried reads 1.5, which pays for one. In
the meter bench (720 runs, seeds 601-604) the runs at one copy to the end fell
from 27 to 9 and 16, for a median lag p99 of 1.95 -> 2.38 s and 2.02 s and late
units of 14.7 -> 16.8 % and 15.0 %.

**A flow relay's keep rules at every node that forwards.** (against
6ae5400f3; strims-sim) Probes bound at 1.25 times the capacity reading,
admission frozen on congestion and a stepped shed, for every node that
forwards rather than one committed to 4 copies or more: best in
`wan_relay`'s cells, but thin-15-10-trickle's stalls tripled (0.32 -> 0.91
a minute), its viewers being relays to the budget too. Without the probe
bound, big relays did worse.

**A flow relay's keep latch, slackless shedding and overdue answers.**
(against 6228ebb81 and 95441328a; strims-sim's `wan_relay`, seeds 1-32, and
robust tier, seeds 2001-2032) Keeping children from 4 copies until below 3,
dropping the 10 % shed slack once `SHED_HOLD` elapsed, and letting a pure
relay's answers wake and preempt fresh pushes globally after 400 ms hurt
`wan_relay` at the knee: Dallas 235 Mbit/s bad minutes at 4250 ms 0.09 ->
0.26 [+0.02, +0.32], New York 185 at 1250 ms 0.41 -> 0.51; robust tier near
neutral (star-31-5 collapses 1 -> 6 of 32, p 0.10). Tested alone on top of
95441328a + `CEILING_RELAX_MAX = 2.0`, the 4 -> 3 copy hysteresis latch alone
had no effect on `wan_relay` (identical to base) and regressed star-31-5
(steady lag p99 ×1.30 [1.03, 1.64], oscillation ×1.53 [1.02, 2.29], excess
lag area ×1.16) by holding overloaded small relays down to 3 copies.

**A stalled link judged by its siblings' excess alone.** (against
6ae5400f3; strims-sim's robust tier) `LoopMeter`'s slow rule as a link's
latest excess 60 ms past its siblings' low quantile, its window not
compared: wan-residential-seed-adaptive's lag p99 x1.30.

## Request control

**A BBR-like request controller.** (`BbrLike`, retired in 3c40ec37) It
halved tail lag behind capped seeds and recovered from round-trip steps in
about a second, but behind a seed with less upload than the bitrate it
delivered 1.5–2.5 points less (viewers' requests overlapped), its p99 was
about 9 % worse on sparse lossy meshes, pulling behind a cable seed on WAN
paths it lagged far behind LEDBAT, and on a shared parent it yielded to
LEDBAT.

**A deadline-aware request scheduler.** (`deadline`, against a356f676)
Switches over pull: a timed out request sampled its channel's answer time
at twice its wait, so liars ranked slow; a request past its channel's mean
answer time plus four deviations was cancelled there and left to the
others; the reader's next missing chunk left its parent's push at the
parent's horizon, not its deadline; and request rounds asked oldest first,
not in the node's order within a group. Readers read chunks as soon as
they arrive and never skip, so a deadline from first sight has no slack to
spend and can only move repairs earlier. Moving them lost (ppspp sim,
16 seeds: wan-mobile ×1.08–1.22, wan-global ×1.08–1.32): overdue pushes
mostly still arrive, and pulling them adds load. The rest tied once an
empty window carried a request (48 seeds: ×0.92–1.03 on capped-seed,
sparse-lossy, wan-mobile, wan-global and residential).

**An adaptive seed's budget rounded up to copies.** (`TMP-copy-round`,
against 2010b658, seeds 3001-3032) To the nearest copy: the peers tier
55 -> 45 of 672 (overload's lag p99 x0.78), but robust's halvings past
their guardrails (halve-7-10 x1.32, halve-7-20 x1.99) and browsers'
halve-31-10 x1.25. Up: browsers 95 -> 125 (star-31-5 3 -> 26). A copy the
budget only partly pays for helps a pull-heavy swarm and overloads a seed
whose uplink falls.

**An adaptive seed's budget remainder as a part copy.** (`TMP-part`
6d0fa192, `DBG_PART`, against 308c0341, seeds 3001-3032) One more holder
took the slots past the whole copies while the window held what the budget
paid for. Variants: its streams the lowest-indexed, those the seed's
tree-fed neighbours announced latest, those it asked for, or a stream at a
time to whoever asked; its slots smoothed (the least pushed over 10 s),
gated on headroom (10 s unsaturated, no standing queue, no holder behind),
or both; the first holder past the copies keeping it; and, in its place,
rounding to the nearest copy while gated clear. A part copy that stayed
mostly empty tied: a child asks the seed only for a stream the seed beats
its parent on, and the budget moves the remainder a quarter copy or more
between checks (the gated one on fresh seeds 3033-3064: peers 48 -> 50 of
672, robust 76 -> 80 of 1248, browsers 100 -> 96 of 1024; the gains at
3001-3032 were the base's luck). The stream lags lie within their noise. A
part copy that filled lost the halvings: robust's halve-7-20 lag p99 x1.25-1.52
(demand, the kept holder), halvings x1.27-1.46 and browsers 95 -> 114
(spread), x1.89 (gated rounding). A seed that writes more reads a higher
capacity, and with its uplink halved under that load its links' least
excess can read no queue for seconds while none of the gate's signals
fires: the remainder left unspent is the headroom that absorbs it.

**Copies counted by their holders' stream subscriptions.** (`coverage`
2a5132b6, against de5fac2e; strims-sim's robust tier) The adaptive seed
counted its copies as its holders' subscribed streams over the stream
count, pending holders included, in its grants, ramp, window and shedding,
where `window_signals` counts each holder but a satellite as a whole copy.
After a halving a holder kept some of its streams and the rest had no seed
subscriber; counted by streams, the seed filled them and
`collapse_halving_lock_in` turned healthy, but more, thinner holders lost
the larger halvings: a tie at 16 seeds, then at 32 more halve-31-20
collapsed 18 against 9 (p=0.04), halve-31-10's lag p99 ×1.33 [1.08, 1.64]
and mesh6-15-5 11 against 4 (p=0.07). Released streams now cover a
holder's cancelled streams.

**Rarest-first requests.** (`TMP-rarest`, against 938a829b) A request
round ordered its candidates by how few channels had announced each
chunk, within the request group or across the round, the node's own
order breaking ties. Both tied the random order within a group (32
seeds: peers 55 -> 50 and 52 of 672, robust 80 -> 74 and 79 of 1248, lag
p99 x0.99-1.01; duplicates, the seed's shares and lag p50 moved no more
than noise does).

**One request through any empty window.** (`one-request`, against
a356f676) A window with nothing in flight always asked for a chunk, which
also ended LEDBAT's silence after a timeout (its 2 KiB minimum is under a
4 KiB chunk for `FLOOR_LOSS_HOLD`). The ppspp sim's pull gained (peers
tier, 32 seeds: large-4mbit and overload ×0.81, wan-mobile ×0.93), the
real stack's busy stars lost (robust tier: star-31-10 and mesh6-31-10
×1.20, star-15-5 and thin-15-10 ×1.15 with timeouts ×1.12–1.28; lock-in
×1.16): there a peer that timed out is better left alone for the hold.
A minimum of two chunks (`deadline`'s `min2`) ends the silence too, and
scored the same in the ppspp sim (48 seeds).

**Thin relays' own uplink queue, by its round trips.** (against 75d9ca91
on the calibrated window model, thin-15-10 at 16 seeds: 11 collapses)
A relay's uploads hold the acknowledgements of what it receives in its
uplink's queue. Pacing all a relay sends (`uplink-pace`: the answer pace's
rule over every DATA write of a node that seeds nothing, 25 ms target,
the links' excess alone) collapsed 16 of 16 with lag p50 5.3 s: in a mesh
of busy thin relays each link's round trip carries the far relay's queue
too, as its echoes wait there, so the relay paces for queues it doesn't
hold. Pacing it on the model's true uplink queue instead (an oracle,
`own-queue-oracle`) collapsed 7 of 16 at 25 ms and 13 at 10 ms: no better
read of the queue cures the cell, as a pace holds a mean while the
acknowledgements wait behind each window's burst. A 15 ms answer target:
16 of 16 (repairs starve).
Uplink queues of 20 or 50 ms in place of 100: 16 of 16 (losses).

**A paced answer rate grown only to twice what answers sent.**
(`answer-validation`, against 1a97c9ad on the calibrated window model)
Thin relays' paced rate swings from 32 KB/s to 1 MB/s, three times their
uplinks, as answers wait for a burst's tokens; capping its growth at twice
the answers' rate over the last quarter span left thin-15-10 collapsing 25
of 32 times (24 without), lag p99 ×1.03 [0.93,1.13]. The cell collapses on
the acknowledgements that wait behind a relay's uploads, not on the
answers' bursts.

**Answers paced from a node's start, and each requester's backlog capped.**
(`gate-suite` 6c9dd0a9, against 82981ba9; `peer-lab`'s `paced_startup`,
c4fe4d13; strims-sim unless marked) Pacing a hybrid node's answers on its
links' latest excess at all times (the answer gate's rule 2) cured 31
viewers' pull lock-in behind a 5 Mbit/s seed (delivery 0.27 → 0.98) but
throttled bursts of repairs elsewhere: WAN and mobile lag p99 ×1.2–2,
timeouts ×2–5, star-15 collapsed 7 of 12. Pacing from the start in a
doubling slow start cured it too, but star-15 collapsed 29 of 32 against 7
and mobile-uncapped's lag p99 went ×1.32–1.41: before a queue forms, delay
can't tell a first burst that will stand seconds below the runner from one
the uplink absorbs, so `AnswerRate` engages on a standing queue. Capping
each requester at 16 chunks and 1 s of age, shed with CHOKE (rule 3),
stopped grabbers (the ppspp sim: the seed's answer share 0.69 → 0.11) but
the slow viewer's cell collapsed 10 of 12: age chokes rotate honest
pullers once their backlogs together pass 1 s. A channel's answers are
held to one window now (`max_pending_requests`).

**Hedged requests.** (`peer-hedge` ad191818, against 574cb99f; `peer-lab`'s
`hedge`) A second request for a chunk already asked of another peer: to a
faster one, or to time a channel whose answer time went stale. Requests are
slow where upload is short, so a hedge adds load where there is none to
spare: sent to the faster peer it doubled the bytes wasted and strims-sim's
starved-seed cell's lag p50 went ×7; as exploration alone the ppspp sim's
capped seed went p99 ×2.5 and collapsed 9–10 of 12 against 2, and no other
collapse count or seed answer share moved. Routing by expected delivery
(`route.rs`) landed without hedges.

**Overdue answers ahead of every peer's pushes.** (against 6ae5400f3;
strims-sim's robust tier) An answer waiting 400 ms let ahead of the pushes
of every link, and at the seed, not only of its own link's at a relay:
seed-starved's stalls 65 -> 105 a minute.

**Asking for a reader's next chunk first.** (against 6ae5400f3; strims-sim's
robust tier) A joiner's blocking chunk asked ahead of its pull window:
wan-residential-seed-event's lag p99 x1.10, and defectors gained in
jitter-15-10. The harness's burst test passes without it.

## Sim model

**Ethernet framing on TCP and UDP links.** (on `tcp-bench`, against
d416f5c4; again on `TMP-wire` c34a9f77, `DBG_WIRE` eth, against 35abc984)
Counting 14 bytes more a TCP or UDP packet, as the testbed's tbf counts
Ethernet's header and the SCTP model charges it, overshoots the testbed.
The bare TCP bench's drops rose where an uplink is shared: two holders on
5 Mbit/s 152 -> 313 against the testbed's 178-192 at first, and with
acknowledgements every two packets bulk 10 -> 29 against 11, holders-10
65 -> 219 against 64, the halving 244 -> 320 against 250. The bench's fit
went 0.104 -> 0.141, and the twin's frame bytes over what its hosts wrote
1.08 -> 1.10 against the testbed's 1.085: the window model sends each write
in packets of its own, which already charges about what the framing
would. Robust's limited-15-10 lag p99 x1.54.

**A replacement for every neighbour that left (ppspp sim).** (against
e7b83b6c, before 1b50e842) Each viewer whose link to a departed one closed
asked for a neighbour once per link lost, however many it still had. It
was also picked by the others asking, so the stayers filled in towards a
full mesh: the cable-seed departure demo (50 viewers, 60 % leaving from
40 s in, seeds 1-4) made 390-437 links a run, against 51-76 asking only
below the arrivals' degree, for no better recovery (graceful, 90 s: lag
peak 571/3008/1913/1536 against 597/2580/2359/2460 ms, back under 1250 ms
in 0/14/50+/9 against 0/14/26/12 s).

**A dcSCTP loss episode cutting the window once.** (WIP 1e6f69cb2, against
6c369578f) A third miss started fast recovery only for data first sent at
or after the TSN where the last recovery ended, so a resend that stale
SACKs behind a full queue read missing after a recovery cut nothing. It
fitted the Chromium halving bench's loss after the step better: the
holders' drops in each burst 3-8 s after it, summed over five runs,
testbed 258/251/180/153/82/59, base 203/126/1/0/0/0, the change
289/169/191/84/33/0. But dcSCTP 8078 (Chromium 156) cuts again for
resends found lost after a recovery ended (retransmission_queue.cc,
`HandlePacketLoss`; outstanding_data.cc, `NackBetweenAckBlocks`), as the
base model does, so the base is the faithful one.

**An offer's transit drawn at its answerer.** (344a5abe3, against
68ef22185) `OFFER_TRANSIT` moved from the offerer's post, where it was fit
(6c369578f) and can reorder a batch's posts, to the answerer's arrival,
unrefitted, with its check's batch join there. `link_open_fit_of` (testbed
less twin): pph seed open/peer, viewer open/peer 0/0/0/-2 -> -2/-2/-2/-4;
the C6 link-setup bench's seed -2/-2 -> -6/-8. The order within a batch
barely shows at the sim's 1 ms step.

## WebRTC links

**A smaller data channel cap.** (`browsers-exp`, against 226a5d43)
`WebRtcConfig::max_buffered_amount` at 32 or 64 KiB in place of 256 KiB,
on the sim-suite's browsers tier. The buffered amount counts the flight
too, so a cap holds back throughput where it would hold back the queue:
halve-15-10 at seeds 2001-2008 collapsed 6 of 8 at 64 KiB against 8 of 8
(lag p99 4.3 -> 2.4 s), and before 8 KiB messages the tier went 191 -> 184
collapsed of 512.

**Larger messages, and messages cut by bytes.** (`browsers-exp`, against
7a90d302; `msg-exp` eba54865's knobs, against 8 KiB cut by bytes;
strims-sim's browsers tier) A frame that shares a message waits for the
rest of it, and one a cut spans waits for the next message. Cut by bytes,
16 KiB collapsed fewer than 8 KiB (309 against 319 of 1024 at 32 seeds)
but broke star-3-10's lag p99 (x2.46) and star-7-20's (x1.77) at both seed
sets. Against 8 KiB's 167 and 165 at two seed sets, one frame a 4.5 KiB
message, which landed (node-core's default), collapsed 128 and 142; the
other arms lost to it: two frames a message (8.5 KiB) 184, 170 and 184 at
three (jitter-15-10 2 -> 9 twice), whole frames in messages up to 16 KiB
194, frames of two chunks 190, cuts by bytes at 4.5 KiB 162 and at 8.5 KiB
166-175.

**A larger channel pacer slack.** (`pacer-exp`, against the channel
pacer) `SLACK` at 24, 32 and 48 KiB in place of 16 on the browsers tier
at seeds 3001-3032: 251, 258 and 273 collapsed of 1024 against 250. 32
KiB cured the pacer's star-3-5 lag (p99 x0.79), which the host pacer
cured too.

**Coalescing a WebRTC link's small writes.** (`channel-pacer`,
`WebRtcConfig::coalesce`) Holding writes under 1 KiB for 10, 25 or 50 ms
after a link's last: at 10 ms 112 collapsed of 512 against 118 on the
browsers tier, and with HAVEs to a peer that announced the chunk at the
tick 101 but star-15-10's lag p99 x1.37. Deferring those HAVEs without
coalescing: 233 collapsed of 1024 against the pacer's 250, and 197 with
the host pacer.

**A host pacer over the channels' summed buffered amounts.**
(`pacer-exp`'s `agg`, `agg2`) Counting every channel's buffered amount
whole let a neighbour behind a slow downlink take its parents' caps
(wan-slow-viewer 14 -> 25 of 32); counting each at most its bandwidth over
the host's horizon undercounted channels whose rate went stale before a
burst (star-31-5 lag p99 x1.36). The host's own round trip (its summed
amounts') is its nearest neighbour's: a cap over it starved an LTE viewer
of `wan_webrtc_channels` (seed 13: lag p50 2.4 -> 14.6 s).

**A held writer's mark that follows the host's cap down.** (`rtc::pace`'s
`HostHold`, against 033a5f699; the meter bench's data channels paced,
behind a DSL bucket, loss, steady, slow and churn on three stacks, 384
runs at seeds 201-216) In place of a mark each poll raises and never
lowers: with the mark at the host's current low mark, which falls with the
cap, the node's blocked writes over 1 s went 3604 -> 3527, against 2353
(over 5 s 610 -> 176, against 99; churn's over 1 s 271 -> 327, against
244); the runs don't show by what mechanism. With the higher of the
refusal's mark and the current one, 2813. Observing the host at the polls
that refuse too moved its estimates (lag p99 x1.10 at seeds 1-8). Lag p99
didn't tell the rest apart.

**HAVEs that wait at every node.** (`thin-rtc`, `pace250-ride`, against
e20aac07, with the pacers' 250 ms rate window) HAVEs that can wait went
only with a frame that carried something else to the peer, or at the
tick, at seeds and at relays without a queue too. With the eager windows
kept, the browsers tier collapsed 131 -> 110 of 1024 but robust's TCP
cells 139 -> 153 of 1248, star-3-5's lag p99 359 -> 878 ms and its
parent changes 0.67 -> 8.67 a minute: a 5 Mbit/s seed's HAVEs past its
queue are what its three viewers pull by and choose parents by. With no
eager HAVEs after a channel opens or a request, browsers collapsed 83
(thin-15-10 32 -> 14, halve-31-10 28 -> 17), but robust 145, lag p99
x1.71 on star-3-5, x1.62 on star-7-10 and x1.49 on limited-15-10, and
the peers tier's grabbers and no-greedy lost delivery; keeping the eager
HAVEs on new channels, star-3-5 went x1.91. A 100 ms rate window in place
of 250 left relays' hosts reading 1.2 times their uplinks (browsers 103
against 83; star-15-5's lag p99 x1.58).

**A browser host's egress pacer on other rules.** (`rtc-pace`,
`rtc-pace-land`, `rtc-pace-v11`, `tmp-*`, against 33ba7038 with a
queued relay's HAVEs at the tick and admission by committed push; browsers
tier at seeds 3001-3032, base 168 of 1024 collapsed) At 1.25 times the
most the links carried (bytes in flight over their round trips) over
10 s, with a 50 ms bucket: on the testbed's browsers it ran at 2.8 times
the seed's uplink and twice a relay's, and held nothing back; 168 -> 149.
At 1.25 times the most they delivered, it held hosts under their demand
(thin-15-10 6 of 8 local seeds against 2); with 0.9 of it while a queue
stood, every host of a swarm of queued relays read its peers' queues as
its own (the excess takes the echoes' way back) and drained to a
collapse (star-31-5, wan-super-peer 8 of 8). At 2.5 times with a 20 ms
bucket, without the growth: 168 -> 108, but every host paced at the first
wave under a 20 Mbit/s uplink while its readings were young, and healthy
stars' request timeouts went x3, their lag p99 x1.2-1.6 (seven
guardrails). Pacing only once a queue had stood 0.5-1 s left the stars
so; 2 s cured them but thin-15-10 collapsed again (its first wave's
losses start it). Going unpaced 2 s after the last queue, not 10, left
timeouts x2.5. Growing 10 % an update: 113, but star-15-10's lag p99
x1.29 and star-15-5's x1.24. Under the browser twin (dcSCTP's SCTP,
serial links), with the growth and browsers held to nine peers, in place of the
400 ms hold (local, star-7-5 at seeds 3001-3016, thin-15-10 and star-31-5
at 3001-3006): a target of 50 or 100 ms took star-7-5's lag p99 x0.90 and
x0.74 of the pacer's without a hold (x0.75 with it), but thin-15-10's lag
p50 x1.26 and x1.53 and star-31-5's x1.22; headroom 4 left star-7-5
(x1.01). Headroom 1.2 and 1.1 there, without the budget: 145 -> 157 and
163 of 1024 collapsed, the WAN cells' lag p99 up.

**Data channel write buffers for 16 KiB.** (`msg-bufs`) With one-frame
4.5 KiB messages a link's two write buffers hold half what two 8 KiB
writes did, and star-7-20's seed read its first wave busy and shed 64
subscriptions at its worst seeds (startup p99 189 -> 415 ms at seed 3009).
Four buffers stopped those sheds (244 ms), but on the browsers tier at
seeds 3001-3032 collapses went 142 -> 168 of 1024 and halve-7-20's lag p99
x1.27: what waits below the runner hides the queue from the upload meter
everywhere else too.

**The first wave's ramp ending after three steps of queue.** (`first-wave`,
`RAMP_OVER` = 3) Two steps of a queue below the runner can be an uplink
that keeps up but queues each burst of the stream, where both steps'
probes met bursts: star-7-20's seed (browsers) kept its 7 copies at its
three shedding seeds (startup p99 320-388 -> 224-230 ms). At seeds
3001-3032 the browsers tier collapsed 130 -> 140 of 1024 (star-31-5 3 ->
10) and robust's TCP cells 143 -> 160 of 1248, lag p99 x1.043 (halve-7-10
7 -> 18, Fisher p 0.01; star-7-10's lag p99 x1.35): where the uplink is
short, the ramp's quarter second more of overshoot costs more than the
bursts' sheds do.

**A host pacer cap over a round trip and 20 ms.** (local, star-7-20 on the
browsers tier at seeds 3001-3032) In place of twice the round trip and 50
ms per channel, so that a burst at a near-full uplink waits in the runner
as it does over TCP: no run shed its first wave (3 before) and lag p99
went 220 -> 185 ms at the median, but the busy time then read the seed's
capacity at its uplink, and the ramp, bounded by the copies that pays
for, took 2 s to its 7 copies: request timeouts 4-21 -> 20-35 a run,
startup p99 to 645 ms. The host pacer's cap had followed the delivered
rate from the first round trips, so a slow start's delay exit would have
held nothing the cap didn't.

**The ramp ending only once its least link shows the queue too.** (offline,
over the ramps' logged readings at seeds 3001-3032) It would have kept
star-7-20's copies, but star-7-10's least links (browsers), where 4 copies
are 105 % of the uplink, read 7-22 ms at 7 of its 13 ends, and TCP's at 3
of 23: under a bursty stream a step's probes can't tell 92 % of an uplink
from 105 %.

**A constant browser peer budget.** (`peer-cap`, `TMP-pch10`, `TMP-pch11`,
`TMP-pch12`, `TMP-pchsf`) Browsers held to nine peers (eight data channel
peers and a server link: the wasm platform's vnic ceiling,
`browser_config`, and the sim's window-model browsers), with vpn's budget
counting open exchanges. On the Docker testbed's thin cell 16 browsers
lagged 8.2/12.2 s at p99 per viewer-second with the budget alone, and
1.2/3.2 s with the pacer set (1.7/4.3 s with the egress pacer's hold),
against about 16 s without; the twin's thin-15-10 collapsed 0 of 32
against 32. At seeds 3001-3032 the browsers tier collapsed 86 of 1024
against 133 without it, but its WAN cells' lag p99 went x1.1-1.5
(wan-global-audience x1.48) and wan-residential-two-streams lost 0.7 % of
its chunks (a guardrail): the budget binds random meshes' early viewers,
whose refused links the sim never replaces. Ten: 94, no guardrail, but
thin-15-10 3 of 32 and one of two testbed runs at 4.3/5.8 s; eleven 105
(thin-15-10 15), twelve 116 (30); nine with the seeds free of it 93. The
budget alone: 171. A constant tuned to one testbed config, where the
pool should follow from what a node's links and hardware sustain.

**Peer pool controls that lost.** (strims-sim's organic net tier, `pool.rs`
flags, seeds 3001-3032) Budgets that start low and grow (`pool-uplink`,
`pool-busy` from four links): startup p99 6-16 s. `pool-busy` and
`pool-shed` on the meter's busy share: thin relays read busy 0.1-0.35 under
standing queues and never shed. `pool-copies` on the most capacity of 30 s:
leaves read 48-110 KB/s (demand, not uplink) and took six links, thin
relays caught spikes and kept eight to ten; 54 collapsed of 672 against
`pool-role`'s 29. Closing the link that stays write-blocked
(`pool-unblock`): the slow viewer's cell 14 -> 7, but 45 against 29, a TCP
cell of two swarms 0 -> 13. Closing the links that gave least
(`pool-recip`): free riders on WAN cells still lag x0.72-0.96 of the honest
viewers, and the honest viewers' lag rises. Shedding a relay's subscribers
whose links hold their data back for 3 s (ppspp, local): one of six
collapsed slow-viewer seeds recovered. A request flight floor of 32 KiB
once a swarm has taken data in for 10 s, in place of 128 KiB: the net tier
28 -> 27, browsers 109 -> 112, robust 93 -> 94 (seeds 3001-3032), the slow
viewer's cell 17 -> 16.

**The slow viewer's relays, before its cause was found.** (organic net
tier, seeds 3001-3032, against b349b355's 20 of 672) A relay admitting and
shedding on the busy time without links that hold their data back, as the
seed's budget reads it: 26 (the slow viewer's cell 14 -> 16). One
requester's hybrid answers capped at a third of the measured capacity while
the uplink reads busy: 28 (15); capped always: 27 (14). Local screens of
the seeds the base collapsed had shown six of eight healthy. The cell's
viewers stalled because a channel model bug wedged an association and the
host's pacer then held every channel (274065c2, 92a33a7b). An adaptive
seed's budget rising at most 25 % a check: halve-15-10 6 of 32 against 5
(local). Counting a stalled channel by its delivery (none for 2 s) in place
of its oldest byte's age: the slow viewer's cell 3 of 32 against 0 (local).

**Reciprocal pool links.** (the recip tier: organic browsers, residential
crowds of 31 and 63, the super-peer, star, thin and global cells, seeds
3001-3032, on `pool-trial`) Keeping the links whose peers sent the most
verified new data, the peers we push to and a seed's unbarred neighbours
(`pool-useful`): 15 -> 9 collapsed against trials alone (not
significant), lag p99 x0.99; with probes and, among equals, the nearest
kept (`pool-near`) as well, 11; where strong uplinks sit didn't move
(uplink against push-tree depth -0.24 -> -0.22 at crowd-31); on the
recip-hostile tier useful and near gave nothing past trials. Probing a
random candidate past the budget once a link is 20 s old, backing off
while probes lose their trials (`pool-probe`; it replaces dialing one
every 15 s, `pool-explore`: super-peer-varying 3 of 32 either way): 0.4
probes a host-minute, 85-100 % kept, the same correlations. Probing the
seed itself, an oracle telling every pool which host it is: offers to the
seed 14 -> 50 a minute and super-peer-crowd-31 4 -> 7 of 32 (a seed takes
one 20 s trial at a time and can't rank strength); the datacenter viewer
alone: it reached the seed at 23 s, as the competing uploads began, and 4
-> 7.

**Strong relays at the source.** (organic browsers on trials and the
seed's copy moves by rank, a75e632f, seeds 3001-3032) A findable seed
(`pool-find`: its address published under its swarm's key, each viewer
dialing it first while under its budget): offers to the seed in the first
30 s 4-12 -> 47-60, its neighbours' median uplink x1.8 on
super-peer-crowd-31, but the recip tier 11 -> 13 collapsed (super-peer-
varying 3 -> 5, super-peer-crowd-31 5 -> 7) and the net tier 9 -> 10, with
star-7-5's lag p99 x1.14 [1.04, 1.25] and the stars' request timeouts
x1.13-1.41: first come brings the fastest dialers, not the strongest. Seed
allocation by reports, bounded before it was built: the datacenter viewer
linked to the seed at 12 s and handed a copy at the next check by an
oracle, super-peer-crowd-31 5 -> 6 of 32 (lag p99 x1.05); linked at 12 s
alone, 3 (x0.97). Reports show a relay's service at 7-9 s at the earliest
and would put it at the seed at 13-17 s, so the tally of what reporters
see non-neighbours relay, and the seed's invites, weren't built.

**Adaptive seed copies held by hysteresis.** Keeping the seed's copies while
its budget paid for 80 % of them (`COPY_KEEP`, against d9fe66b9, seeds
3001-3032 and 3033-3064): the net tier 9 -> 6 but 7 -> 8, super-peer-varying
3 -> 1 but 3 -> 5 (lag p99 x1.12), and robust's halve-7-20 lag p99 x1.70
(a guardrail): copies kept past the uplink after it halved. Holding the
budget at the largest capacity reading of the last 3 s (`pfd18` ead41a2e,
on `pfd17`; strims-sim's robust tier, 32 seeds) lost the same way:
halve-31-20 collapsed 15 against 9, the residential seed's step case 15
against 6, and halve-7-20, the cell it aimed at, didn't gain. Ranking the
holders a seed keeps by whether its pushes to them kept up, ahead of their
reporters: super-peer-varying 1 -> 3 of 32 (local).

**Pool links closed for silence.** Closing a link silent in every swarm
(`pool-silent`, with ppspp's silence rule, thin-15-10 with a fifth free
riders, local): the honest viewers' lag p99 3.35 -> 4.7 s; a free rider
dropped links again elsewhere, and the churn cost more than its slot. Holding
a silent peer's answers only while a queue stands, in place of an
allowance: it still took 86 % of the stream between queues.

**Challenging children for liars.** A relay asking each subscriber every 3 s
for the newest chunk it announced, and counting it silent after two
unanswered (local, seeds 3001-3016): liars lagged x4.6 of the honest viewers
on thin-15-10 (x2.0 before) and x10.7 on wan-global-audience (x0.78), but a
relay whose uplink fell to half the stream couldn't answer in time and its
parent shed it (the ppspp sim's slow parent, lag p99 1.10 s against 1 s),
and a liar that answers its parents' challenges alone passes them.
