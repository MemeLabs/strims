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
- Turn on milp's lease plan in production (`set: [Lease=730h]` in the infra
  config's `fleet.<env>`) once ovh-vps's first buy is watched.

## Market

- Refresh the market snapshot from the live accounts, with the user's
  go-ahead, and on a schedule after that.
- Put each account's configured limits in snapshots: Hetzner and Vultr
  report no quotas, so the sim lets a fleet grow past what the accounts
  allow.
- Build a load tool for strims-svc relays: a source publishing streams at
  real bitrates and chunk sizes, and a load generator running many viewers
  in one process over the transports browsers reach relays by, uploading
  nothing so the relay carries them all. It boots the relay under test on
  a bare VM, without k3s (its binary, a headless profile, and swarms
  assigned as fleetd assigns them), raises its per-source connection
  limits, ramps viewers until their delivery degrades (late chunks,
  stalls), and records the relay's egress Mbps and kpps, its CPU and its
  own metrics along the ramp. It runs on one host for development and on
  cloud VMs through cloudctl.
- Measure relay egress with it on one 4 vCPU / 8 GB hourly cloud plan per
  vendor (Hetzner cx33, or cpx32 while cx33 is out of stock; OVH d2-8;
  Vultr vhp-4c-8gb-amd): the egress at which its viewers' delivery
  degrades, and whether CPU or the network binds there. Record each
  vendor's Mbps per CPU in `calibration.yaml` for all its plans, capacity
  linear in CPUs up to the network's ceiling. Today only cx23 has a
  figure, typed by hand; the rest are half their NIC or 100 Mbps per CPU.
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

## Simulator

- Score controller arms in the sim lab: a paired scorecard of a fleet
  experiment's arms over `fleet_runs_of` (score, cost, bad share, with
  intervals), in place of `fleetsim compare`'s.
- Give each node a true relay capacity drawn around its plan's estimate:
  a bias by account and location and a spread by node, the controllers'
  estimate (`fleet.Capacity`) unchanged. Today a node's capacity is that
  estimate exactly, so no controller meets a relay that underdelivers.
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
- Add a scenario with the accounts' real limits, and one with an event
  announced ahead.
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
- milp: price traffic by account pool in the objective, beside the full-load
  price per Mbps it picks offers by.
- milp: forecast from each region's daily profile, learned from telemetry.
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
- milp: while a planned node boots, put the demand its hub can't take on
  serving relays with room at the swarm's other hubs, and give a swarm
  new since the last solve the nearest relay with room. Today `apply`
  leaves it unplaced until the planned node serves (a lead time of ~5 min
  plus up to a minute's step), or until the next solve.
- milp: retune `Headroom` (0.4 of the stream rate, added to the relay
  share) and `Util` (0.7), which together plan ~2.4× the expected relay
  egress, against measured capacity; the fitted stall curve's knee is at
  slack 0.96. In the month scenario (18 days) plain milp runs at 0.30 of
  its capacity, and carrying the same egress on d2-8 at 70 % would cost
  27 % of its bill.
