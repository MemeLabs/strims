# Plan

Forward-looking work only. What exists is described by the code.

## Production path

- Let relays accept a shared path, so one latency-routed name can front them
  all: the WS listener takes only `/<own profile key>`
  (`crates/strims-node/src/transport.rs`), and invitations pin one relay's
  key.
- Put the relays on one network, so a viewer bootstrapped through any relay
  finds a swarm's holders on the others; today each is an island with its
  own (`infra/fleet/image/relay.sh`).
- Route cloud pushes to their ingress relay through the same latency name.
- Have relays report what `fleet.Telemetry` carries: state, egress, the
  swarms they seed, and per swarm the viewers bootstrapped through them and
  their upload to it.
- Build a production `fleet.Env`: the accounts in `infra/pkg/cloud`,
  `SwarmControl` as relays' autoseed rules, and `DNS` as a latency-routed
  record provider (Route53 or similar), which `infra/pkg` doesn't have yet.
- Run a controller in shadow against production telemetry, logging the
  actions it would take, before it acts.
- Retire the legacy infra CLI (`infra/cmd/cli`, `infra/internal`,
  `infra/pkg/node`) once the controller replaces it, when the user says.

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

- Put fleetsim's runs in the sim lab: write their tables (actions, relays,
  bill, ticks, swarm ticks, results; now CSV beside a schema file each
  under target/fleet-sim) as parquet chunks into its cache, declare their
  columns in `crates/strims-wan/fields.toml`, and the controllers' metrics
  and dimensions in `metrics.toml` (creates, retires rebought in the same
  hub, relay lifetimes, bad minutes by kind, cost), so `simdb.py lake`,
  scorecards and the console read controller runs in place of scripts.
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
- milp: price traffic by account pool in the objective, beside the full-load
  price per Mbps it picks offers by.
- milp: forecast from each region's daily profile, learned from telemetry.
- milp: tune its knobs on seeds held out from the comparisons.
- Write an example controller in another language over `jsonctl`.
