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
  swarms they seed, and per swarm the viewers bootstrapped through them and
  their upload to it. The node's metrics (`strims.debug.v1.Debug`) have no
  count of viewers by the relay they bootstrapped through.
- Add a saturation signal to relays' reports (send queue, drops or CPU)
  beside their egress, which alone can't tell a swarm needing less from a
  relay capped below its estimate.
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
- Build a production `fleet.Env`: the accounts in `infra/pkg/cloud`,
  `SwarmControl` as relays' autoseed rules, and `DNS` as a latency-routed
  record provider (Route53 or similar), which `infra/pkg` doesn't have yet.
  Its telemetry lists the accounts' nodes that carry the fleet's label,
  booting ones included, beside the relays' reports: from reports alone
  milp buys a booting node again at each solve, and from every node it
  would retire the k3s server.
- Put a reconciler between the controllers and the `Env`. A controller
  returns a desired state: the relays kept, the relays routed, each
  swarm's relays, and buys as named nodes (a taken name is a buy done). The
  reconciler converges to it from what it observes (the labelled nodes,
  the relays' reports), holding actions in flight until reports confirm
  them; acts idempotently, each action with its own deadline and backoff
  and a failure kept to its account or object; retires in order (unroute,
  wait out the DNS TTL and drain, delete); and enforces spend and rate
  limits and a kill switch.
  Today milp acts on the `Env` itself and diffs swarms against its own
  memory: a restart orphans its assignments and reuses its node names,
  which `Create` refuses, and one failed call ends the step.
- Unroute relays that stop serving, through the DNS provider's health
  checks or the reconciler: the sim's name answers only relays that serve
  (`routedNow`), and the deployed Cloudflare records check nothing.
- Boot a bought node into a relay from its `NodeSpec`: user data that
  joins the fleet's k3s cluster with the fleet's labels, as
  `infra/fleet/cloud-init.yaml.tftpl` does, so the relay DaemonSet and its
  certificate reach it. milp buys with a name, location and plan alone.
- Run the controller as a service: a command that builds the production
  `Env` and steps the controller and reconciler, ships the HiGHS binary,
  holds the accounts' credentials and the fleet profile's password, and
  keeps what a restart can't observe
  (milp's learned relay shares).
- Run a controller in shadow against production telemetry, the reconciler
  with its actions off, logging the actions it would take, before it acts.
- Retire the hand-listed relays in `infra/fleet/main.tf` and their
  Cloudflare records (`dns.tf`) once the controller makes the relays.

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
- Give the market the failures a real outage brings: account APIs that
  error or time out for a span, creates that never run, nodes that run but
  never serve, and blackouts that silence a location's running nodes; and
  score a controller's failed step rather than end the run. Today an outage
  only sells offers out, which milp buys around: all of Hetzner out across
  the week's second evening peak costs 48 % more and adds no bad minutes (seeds
  1-4).
- Run the reconciler under the controllers, with actions that take time,
  fail or are lost, and controllers that restart, so the sim scores what
  ships. Today the sim's levers act at once and fail only where a relay is
  gone or full.
- Refit the swarm model's path efficiency, and fit its added lag, to
  strims-sim runs with relays past 38 ms from their viewers under the flow
  controller (`hack/sim-farm/matrices/relay-fit*.toml`, `fleetsim fit`, a
  minute bad where it stalls or misses frames: `bad_minutes_of`), once
  flow sends a far relay's viewers what they lack (crates/PLAN.md). Until
  then a relay 72 ms or more away carries a fixed rate whatever its
  uplink, which no EtaRTT fits.
- Refit the swarm model's stall curve once flow's relay keeps its
  children when its own queue rises (crates/PLAN.md). Its knee (1.1, a
  280-290 Mbit/s relay for 100 viewers on 4 Mbit/s beside it) is that
  shedding's: without it the knee falls to about 220-250 Mbit/s.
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
- Keep stepping through an account's outage: an account whose API fails is
  down, its offers leave the view and its nodes stay as they are. Today an
  error from any account's catalog, availability, create or delete ends the
  step (`fleet.Viewer.View`, milp), freezing routing, assignments and buys
  at every vendor.
- milp: back off an offer, location or account whose creates are refused,
  so the next solve buys elsewhere. Today it asks again at every solve
  while the account's availability lists the offer.
- milp: count a relay's capacity only while it serves or is within its
  lead time and boot: retire a node not serving by its lead time's p95
  plus boot, and plan without relays that stopped reporting. Today the
  solve counts every provisioning or running relay, so one stuck booting or
  gone dark covers its hub while its swarms stay short.
- milp: price traffic by account pool in the objective, beside the full-load
  price per Mbps it picks offers by.
- milp: forecast from each region's daily profile, learned from telemetry.
- milp: tune its knobs on seeds held out from the comparisons.
