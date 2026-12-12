// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
)

func TestMarket(t *testing.T) {
	sc, err := sim.ParseScenario([]byte(base[:len(base)-len("market: {accounts: [hetzner]}\n")] + `
market:
  accounts: [hetzner, ovh_ca]
  outages: [{account: hetzner, location: nbg1, from: 0s, to: 1h}]
fleet: {boot: 2m}
`))
	if err != nil {
		t.Fatal(err)
	}
	var id string
	var states []cloud.State
	var serving []bool
	var errs []error
	run(t, sc, &script{do: func(ctx context.Context, env fleet.Env, step int) {
		h := env.Accounts().Get("hetzner")
		switch step {
		case 0:
			_, err := h.Create(ctx, cloud.NodeSpec{Location: "nbg1", Plan: "cx23"})
			errs = append(errs, err)
			n, err := h.Create(ctx, cloud.NodeSpec{Location: "fsn1", Plan: "cx23"})
			errs = append(errs, err)
			id = n.ID
			ovh := env.Accounts().Get("ovh_ca")
			for range 9 {
				_, err = ovh.Create(ctx, cloud.NodeSpec{Location: "GRA11", Plan: "b2-7"})
			}
			errs = append(errs, err)
		case 30:
			errs = append(errs, h.Delete(ctx, id))
		}
		if n, err := h.Get(ctx, id); err == nil {
			states = append(states, n.State)
		} else {
			states = append(states, "gone")
		}
		for _, r := range env.Telemetry().Relays {
			if r.ID.Node == id {
				serving = append(serving, r.Serving)
			}
		}
	}}, sim.Options{Seed: 3, Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 1, 60)})

	if !errors.Is(errs[0], cloud.ErrSoldOut) || errs[1] != nil || !errors.Is(errs[2], cloud.ErrQuota) || errs[3] != nil {
		t.Errorf("errors %v", errs)
	}
	if states[0] != cloud.StateProvisioning || states[29] != cloud.StateRunning || states[30] != cloud.StateDeleting || states[32] != "gone" {
		t.Errorf("states %v", states)
	}
	first := -1
	for i, s := range serving {
		if s && first < 0 {
			first = i
		}
	}
	if first < 2 || first > 15 {
		t.Errorf("serving from step %d: %v", first, serving)
	}
}

func TestOracle(t *testing.T) {
	sc := unit(t, "")
	var seen []int
	run(t, sc, &script{do: func(_ context.Context, env fleet.Env, step int) {
		if o := env.Oracle(); o != nil {
			n := 0
			if v, ok := o.Viewers(env.Now().Add(10 * time.Minute))["s0"]; ok {
				n = v[geo.Tokyo]
			}
			seen = append(seen, n)
		}
	}}, sim.Options{Oracle: true, Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.Tokyo, 7, 30)})
	if len(seen) == 0 || seen[0] != 7 || seen[25] != 0 {
		t.Errorf("oracle saw %v", seen)
	}
	run(t, sc, &script{do: func(_ context.Context, env fleet.Env, _ int) {
		if env.Oracle() != nil {
			t.Error("a scored run has an oracle")
		}
	}}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.Tokyo, 7, 3)})
}
