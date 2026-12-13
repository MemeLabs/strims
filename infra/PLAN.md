# Plan

Forward-looking work only. What exists is described by the code.

## Production path

- Run every relay as a device of one fleet profile, so one latency-routed
  name fronts them all at one `/<profile key>` path and a viewer
  bootstrapped through any relay finds a swarm's holders on the others.
  Today each relay makes its own profile and network on first boot and
  keeps its password beside its store (`infra/fleet/image/relay.sh`). A
  relay's `strims-svc` boots without a profile, and the controller unlocks
  it by signing in: with a pairing token from a replica the first time,
  with the password after a restart. The password stays in the controller
  and the relay's memory. The reconciler deletes a retired relay's device
  record.
- Route cloud pushes to their ingress relay through the same latency name.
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
- Serve `strims-svc`'s API on the node's `flannel-wg` address, where the
  controller signs in, sets autoseed rules and reads reports; today it
  listens on loopback. The relay stays on the host network, whose pod IP
  is the node's public address: hostPorts would put WebRTC's UDP behind
  flannel's `--random-fully` masquerade. The downward API doesn't expose
  the address: `relay.sh` reads it from the interface (iproute2 in the
  image), waiting for flannel to configure it. The controller watches the
  nodes labelled `strims.gg/role=relay` with client-go, under a
  ClusterRole that gets, lists and watches nodes, and takes each one's
  address as the network address of its IPv4 `spec.podCIDRs` entry, which
  flannel puts on `flannel-wg`.
- Sign in only to relays whose node matches one the accounts list as
  bought, by name (the VM's hostname, which the controller chose) and by
  `ExternalIP` (k3s's `node-external-ip`, the VM's public address), from
  the same node watch: the k3s join token rides in user data, so a node
  joined with a leaked one would otherwise be handed the fleet's password.
- Implement `production.Relays` over the relays' `strims-svc` APIs:
  `Report` from their reports, and `SwarmControl` as their autoseed rules.
- Boot a bought node into a relay from its `NodeSpec`: user data that
  joins the fleet's k3s cluster with the fleet's labels, as
  `infra/fleet/cloud-init.yaml.tftpl` does, so the relay DaemonSet and its
  certificate reach it. milp buys with a name, location and plan alone.
- Run the controller as a service: a command that builds
  `production.World` from the infra config's accounts and `dns.relay_zone`
  key and tofu's `relay_zone_id`, refreshes it before each
  `reconcile.Loop` step, ships the HiGHS binary,
  holds the accounts' credentials and the fleet profile's password, and
  stores what a `fleet.Persistent` controller saves (milp's learned relay
  shares) across its restarts.
- Run a controller in shadow against production telemetry, the reconciler
  `Frozen`, logging the actions it would take, before it acts.
- Retire the hand-listed relays in `infra/fleet/main.tf` and their
  Route53 records (`dns.tf`) once the controller makes the relays.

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
- Refit the swarm model's path efficiency, and fit its added lag, to
  strims-sim runs with relays past 38 ms from their viewers under the flow
  controller (`hack/sim-farm/matrices/relay-fit*.toml`, `fleetsim fit`, a
  minute bad where it stalls or misses frames: `bad_minutes_of`), once
  flow sends a far relay's viewers what they lack (crates/PLAN.md). Until
  then a relay 72 ms or more away carries a fixed rate whatever its
  uplink, which no EtaRTT fits.
- Refit the swarm model's stall curve to flow's relay as it is now. Its
  viewers' bad minutes at 1250 ms hold at 0.07-0.10 from 250 to 340 Mbit/s
  in New York (0.67, 0.57 and 0.18 before its relay kept its children), so
  the knee (1.1, a 280-290 Mbit/s relay for 100 viewers on 4 Mbit/s beside
  it) lies below `relay-fit`'s lowest uplink, 250 Mbit/s: extend its
  uplinks down to where bad minutes rise, and refit.
- Fit the viewer-upload knobs (UplinkUse, ViewerUpload) to strims-sim:
  beside a relay, viewers on 2 Mbit/s uplinks halve their bad minutes at
  slack 1.46, those on 4 Mbit/s at 1.07 (`relay-fit-viewers.toml`).
- Fit the relink charge (`Reconnect`: 5 s for each viewer whose supplier
  leaves, a twelfth of the bad minute a stall makes) to strims-sim: the
  bad minutes of the viewers a relay supplied when it leaves `wan_relay`
  mid-stream, abruptly and after handing its viewers off.
- Fit Shortfall to strims-sim: cells the swarm model counts short (every
  minute bad) have 77-89 % of their minutes bad in `relay-fit`.
- Convert real viewer counts to the demand trace, once there is data.
- Add a scenario with the accounts' real limits, and one with an event
  announced ahead.

## Controllers

- milp: charge each retire the relinks it costs viewers, at the fitted
  `Reconnect`. In the week scenario it rebuys 42-49 % of the relays it
  retires in the same hub within 10 minutes, which saves nothing on the
  bill.
- milp: learn relay capacity from the saturation signal, per relay with a
  prior per plan and location, and plan on it: the capacity row, buy
  costs, the offer ranking and `observe`'s saturated test. Today a relay
  capped below its estimate never reads saturated (90 % of the estimate),
  so its swarms' relay share falls and milp buys less while their viewers
  stall.
- milp: price traffic by account pool in the objective, beside the full-load
  price per Mbps it picks offers by.
- milp: forecast from each region's daily profile, learned from telemetry.
- milp: tune its knobs on seeds held out from the comparisons.
