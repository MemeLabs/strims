# Plan

Forward-looking work only. What exists is described by the code.

## Production path

- Prune deleted devices from replication: a store keeps every replica's
  checkpoint, a deleted device's too, and refuses more than 1,024
  replicas (`MAX_REPLICAS`), so a fleet profile whose relays come and go
  stops replicating once that many have paired.
- Route cloud pushes to their ingress relay through the relay zone's own
  name, which routes by latency.
- Add a saturation signal to relays' reports (send queue, drops or CPU)
  beside their egress, which alone can't tell a swarm needing less from a
  relay capped below its estimate. The uplink meter's readings aren't
  one: its capacity reads low on an underused link, and the seed budget
  spends 70 % of it (`ALLOC_UTILIZATION`).
- Run fleetd unfrozen (`frozen: false` in the infra config's `fleet.<env>`)
  once its log of the actions it would take over production telemetry looks
  right.
- Run a relay pod per `fleet.RelayCeilingMbps` (one relay process's
  most, 1.78 Gbit/s on cpx32) of a node's advertised bandwidth, then lift
  the ceiling out of `fleet.Capacity`; today the relay is a DaemonSet on
  the host's port 443, one a node.
- Turn on milp's lease plan in production (`set: [Lease=730h]` in the infra
  config's `fleet.<env>`) once ovh-vps's first buy is watched.

## Market

- Refresh the market snapshot from the live accounts, with the user's
  go-ahead, and on a schedule after that.
- Put each account's configured limits in snapshots: Hetzner and Vultr
  report no quotas, so the sim lets a fleet grow past what the accounts
  allow.
- Record every account's availability on a schedule, across restarts:
  when each offer (plan at location) turns orderable and when it sells
  out. Seed it with the trackers' history: vps-in-stock.ovh (OVH's 2027
  VPSes, 30 days of per-datacenter windows) and radar.iodev.org (Hetzner
  Cloud capacity).
- Fit each offer's stock from that record: the time between its windows
  and their length, and from them the expected wait until it is next
  orderable.
- Measure create-to-running times for the offers the sim gives per-kind
  default lead times.
- Metal: write a Hetzner Robot driver.
- ovh-vps: watch its first buy through delivery, the rebuild (the
  cloud-init seed its postInstallScript writes must bring the relay's
  `#cloud-config` up), the rename and the cancellation, which only fakes
  have run. Check there what only the fake says: a delivered order's
  detail has the VPS's serviceName as its domain, its extension has a
  `vps_datacenter` configuration, the rebuild offers an image named
  `Ubuntu 24.04`, and the checked-out cart stays listed.
- ovh-vps: order the upfront6 and upfront12 terms, which Create refuses
  until cancelling one at its engagement's end is verified.
- oci: write Nodes and Usage, then register the driver and add the
  account's `cloud.oci` entry to the infra config: a VCN and subnet for
  relays in infra/fleet's tofu, an arm64 relay image for A1, and a relay
  load that keeps an Always Free node out of idle reclaim (Oracle
  reclaims one whose CPU p95, network and memory all stay under 20 % for
  7 days).
- oci: subscribe a second region once Oracle raises the tenancy's
  subscribed-region limit (1 for pay-as-you-go; a Console limit request),
  and re-record the market. A region outside North America and Europe
  bills its egress at another rate in the same account pool, so first
  bill each pool member's egress at its own offer's rate: today the pool
  bills at the first node's.

## Simulator

- Score controller arms in the sim lab: a paired scorecard of a fleet
  experiment's arms over `fleet_runs_of` (score, cost, bad share, with
  intervals), in place of `fleetsim compare`'s.
- Give each node a true relay capacity drawn around its plan's estimate:
  a bias by account and location and a spread by node (the benchmark
  uploads behind `calibration.yaml`'s estimates spread 550-2,400 Mbit/s),
  the controllers' estimate (`fleet.Capacity`) unchanged. Today a node's
  capacity is that estimate exactly, so no controller meets a relay that
  underdelivers.
- Refit the swarm model's path efficiency past 72 ms, and fit its added
  lag, to strims-sim's `wan_relay` under the flow controller
  (`hack/sim-farm/matrices/relay-fit*.toml`, `fleetsim fit`), once flow
  sends a far relay's viewers what they lack (crates/PLAN.md). Until then
  a relay 118 ms or more from its viewers carries a fixed rate whatever
  its uplink, which no EtaRTT fits, and the fit stops at Dallas (38 ms).
  London's relay (72 ms) carries what its viewers lack, but its cells all
  lie past their knee, where 3-18 % of their minutes are bad against
  near relays' 1-4 %: the stall curve needs a distance term for them.
- Fit ViewerUpload's caps (in bitrates) to strims-sim: `relay-fit`'s
  viewers upload under a bitrate each, so only viewers on uplinks several
  bitrates wide beside a starved relay would show them.
- Convert real viewer counts to the demand trace, once there is data.
- Split a city's relay traffic among a swarm's relays as the swarm
  protocol does, its ingress among them. Today the sim gives each city's
  deficit whole to its nearest holder, the ingress on a tie
  (`partition`), so the relay a push lands on carries its hub's viewers
  alone: Oracle's free node at Ashburn, the ingress of 30-56 % of
  swarm-ticks in the month sweep, carried 13-93 TB a month. Measure the
  split in strims-sim first: a relay-fit matrix whose swarm is pushed
  through one relay, with one to three more at varied distances from its
  viewers, recording each relay's share of the relays' upload by viewer
  city (`UploadDistribution`). Fit `partition` and `allocate` to it as
  `fleetsim fit` fits the stall curve, judged by their correlation.
- Add Vultr's and the OVH VPS accounts' node limits to the snapshot
  (`drivers/snapshot_test.go`'s limits), as Hetzner's are.
- Add a scenario with an event announced ahead.
- Bill OVH VPSes as OVH does: the first payment is a full month, and a
  bought VPS's `serviceInfos` shows whether renewals then fall on the 1st.
- Draw each offer's stock from its fitted windows, in place of the
  `sold_out` process, so a controller meets VPS and cx stock as the live
  accounts do.

## Controllers

- milp: charge each unassign and retire the relinks it costs viewers, at
  `Reconnect` a supplied viewer. Relinks are 98k of its 477k bad
  viewer-minutes in the week scenario (seeds 1-4), and it rebuys 33-45 %
  of the relays it retires in the same hub within 10 minutes, which saves
  nothing on the bill.
- milp: learn relay capacity from the saturation signal, per relay with a
  prior per plan and location, and plan on it: the capacity row, buy
  costs, the offer ranking and `observe`'s saturated test. Today a relay
  capped below its estimate never reads saturated (90 % of the estimate),
  so its swarms' relay share falls and milp buys less while their viewers
  stall. A saturated relay uploads 0.92 of its uplink (strims-sim's flow,
  `RelayUse`), so the test has 2 % to spare.
- milp's lease plan: price holds and layers at their compute, and their
  traffic as the hourly solve does (each pool's overage rate on the
  blocks' expected egress past its nodes' allowance at `Util`); today it
  prices them a month at `Util` load, overage included.
- milp: forecast from each region's daily profile, learned from telemetry.
- milp: price each node's traffic from the egress it is expected to
  send, learned from its own history by hour of day and by whether it was
  routed, and each pool's allowance as the period's budget: its use so far
  (`cloud.Usage`, carried in the view; the sim's accounts report only
  `Accrued`, so they report their pools and nodes as the drivers do) plus
  its expected egress to the period's end gives each TB's expected
  overage. Encode no rule for any kind of node: from those prices alone,
  a node free to run whose overage is dear should come out kept all month
  and used off-peak. Today milp prices a pool's egress from its plan's
  flows, past an allowance taken off as a flat rate, and never sees what a
  node sent: Oracle's free node, kept as the ingress of 29-100 % of
  swarm-ticks, carried 10-49 TB a month against its free 10 TB in the
  month tiers. Gate it on those tiers against main, and look at when in
  the day the free node's egress falls.
- milp: tune its knobs on seeds held out from the comparisons.
- milp: find why the lease plan raises big swarms' stalls when it holds
  small month-term nodes (sold-out with the ovh_*_vps accounts capped at 0
  instances): its swarms sit on fewer relays, and capping holds at
  1000 Mbps makes it worse. Settle it before enabling Lease where VPS stock
  is short.
- milp: plan in classes of equivalent offers at a hub, a scarce one with
  a stocked one of its capacity (OVH's VPS-2 2027 with d2-8; Hetzner's
  cx33 with cpx32). A class's node costs its stocked member until the
  scarce one's expected wait ends, and the scarce one after. Every plan,
  the lease plan's included, prices scarce members this way, so none
  leaves the catalog while out of stock.
- reconcile: fill each class's nodes with its cheapest orderable member,
  and when a cheaper member turns orderable, buy it, move the replaced
  node's swarms and routes to it, and retire the replaced node at its
  term's end.
- milp: retune `Headroom` (0.4 of the stream rate, added to the relay
  share) and `Util` (0.7), which together plan ~2.4× the expected relay
  egress, against the planning capacity (`fleet.Capacity`); the fitted
  stall curve's knee is at slack 0.96. In the month scenario (18 days,
  seed 1) plain milp runs at 0.22 of its capacity on 55 relays at peak,
  4.7 % of its viewer-minutes bad, and carrying the same egress on d2-8
  at 70 % would cost 14 % of its bill.
