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

- Fit the swarm model's stall curve, path efficiency and added lag to
  strims-sim runs with relays at WAN sites (`hack/sim-farm/matrices/relay-fit*.toml`,
  `fleetsim fit`), a minute bad where it stalls or misses frames
  (`bad_minutes_of`), under the flow controller; relays past about
  120 ms once flow sends a far relay's viewers what they lack
  (crates/PLAN.md).
- Convert real viewer counts to the demand trace, once there is data.
- Add a scenario with the accounts' real limits, and one with an event
  announced ahead.

## Controllers

- milp: charge each create, so it stops buying and retiring relays through
  the day.
- milp: price traffic by account pool in the objective, beside the full-load
  price per Mbps it picks offers by.
- milp: forecast from each region's daily profile, learned from telemetry.
- milp: tune its knobs on seeds held out from the comparisons.
- Write an example controller in another language over `jsonctl`.
