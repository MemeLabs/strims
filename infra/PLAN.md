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
- Measure relay egress for the plans without a measurement, which the sim
  and controllers size from their NIC or CPU count, and record it in
  `calibration.yaml`.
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
- Draw each offer's stock from the accounts' availability over time. The
  sim sells every offer but for its `sold_out` process, while the
  2026-12-14 snapshot shows 0 of 80 ovh_ca_vps and 2 of 100 ovh_us_vps
  offers orderable, and Hetzner's cx plans are orderable only now and then;
  record the live accounts' availability on a schedule to fit it.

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
- milp: value holding a node of a scarce offer (Hetzner's cx, OVH VPSes)
  by how rarely the offer is orderable, so the lease plan keeps one through
  a slack month it would otherwise give up and fail to buy back.
