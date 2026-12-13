# Plan

Forward-looking work only. What exists is described by the code.

## Production path

- Prune deleted devices from replication: a store keeps every replica's
  checkpoint, a deleted device's too, and refuses more than 1,024
  replicas (`MAX_REPLICAS`), so a fleet profile whose relays come and go
  stops replicating once that many have paired.
- Route cloud pushes to their ingress relay through the relay zone's own
  name, which routes by latency.
- Have relays report what `fleet.Telemetry` carries: state, egress, the
  swarms they seed and their upload to each, and each swarm's viewers by
  where they are. A swarm's upload is a byte total the ppspp runner keeps
  per swarm under either controller, reported beside the swarm in the
  node's metrics (`SwarmInfo`), from which the controller takes rates:
  per-channel stats are finer than it needs, and a channel's go when it
  closes. A viewer opening a swarm publishes a record for it to its links,
  its bootstrap relay's among them. Give each vnic link its transport's
  remote address (the TCP or WebSocket peer, WebRTC's selected remote
  candidate), which links lack today: a relay keeps with each record it
  stores the address of the link it came over, truncated to its /24 (IPv4)
  or /48 (IPv6), and reports per swarm, by the record's hash, each holder
  as the first 4 bytes of its host id's SHA-256 with that prefix. It
  leaves out records from peers whose certificate on the network its own
  profile issued, its fellow relays: every relay seeding a swarm publishes
  a record for it and the relays link to each other, so counted as viewers
  they would keep a swarm whose viewers left from ever reading empty, and
  add each relay's own location to its swarms' viewers, pulling placement
  towards where relays already are. The controller counts each viewer once
  by its hash across relays and places it at a GeoIP city database's
  coordinates for its prefix (DB-IP's IP-to-City Lite, CC BY): the
  controller alone holds the database, and keeps places, never prefixes.
  `SwarmReport.Viewers` becomes viewers by place, which the sim fills from
  its viewers' cities, and the controllers weight hubs and regions by it:
  the relay a viewer bootstrapped through, which they weight by today,
  places it only when a relay stood near it as it joined. The store's
  bound (`peer_index_max_records`, 5,120 records per network) holds a
  relay's report under 80 KiB; raise it on relays that undercount.
- Add the stream rate each swarm's controller measures (legacy's and
  flow's) to the node's metrics, for `SwarmReport.BitrateMbps`: a
  listing's rendition bitrate is nominal, 0 when unknown, and absent for
  a stream of one rendition.
- Add a saturation signal to relays' reports (send queue, drops or CPU)
  beside their egress, which alone can't tell a swarm needing less from a
  relay capped below its estimate. The uplink meter's readings aren't
  one: its capacity reads low on an underused link, and the seed budget
  spends 70 % of it (`ALLOC_UTILIZATION`).
- Fill `production.Svc`'s reports from the relays' metrics (egress,
  swarms, ingress, as above), and make its `Assign` and `Unassign` set the
  relays' autoseed rules.
- Run the controller as a service: a Deployment on the core whose command
  builds `production.World` from the infra config's accounts and
  `dns.relay_zone` key, tofu's env, `relay_zone` and `relay_zone_id`, and
  `Options.Boot` from tofu's `relay_user_data` and the operator's SSH key,
  over a `production.Svc` of the cluster it runs in (`kube.Open("")`) and
  the home at `ws://home.strims:8083/api`. Its ServiceAccount's ClusterRole
  gets, lists and deletes nodes and lists pods in `strims`. It refreshes the World
  before each `reconcile.Loop` step, ships the HiGHS binary, holds the
  accounts' credentials and the fleet profile's password in a Secret, and
  stores what a `fleet.Persistent` controller saves (milp's learned relay
  shares) across its restarts.
- Run a controller in shadow against production telemetry, the reconciler
  `Frozen`, logging the actions it would take, before it acts.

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
- Metal: write a Hetzner Robot driver, and let the controllers choose
  monthly-term offers.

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
