// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"context"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// RunBooted runs sc under c, giving before each of its steps the viewers
// each relay bootstrapped, which the reports, by place, leave out.
func RunBooted(sc *Scenario, c fleet.Controller, o Options) ([]map[fleet.RelayID]int, *Result, error) {
	var s *Sim
	var at []map[fleet.RelayID]int
	b := &booted{Controller: c, step: func() {
		by := map[fleet.RelayID]int{}
		for _, st := range s.liveStreams() {
			for k, n := range st.viewers {
				if k.boot != (fleet.RelayID{}) {
					by[k.boot] += n
				}
			}
		}
		at = append(at, by)
	}}
	s, err := newSim(sc, func() fleet.Controller { return b }, o)
	if err != nil {
		return nil, nil, err
	}
	r, err := s.run(context.Background())
	return at, r, err
}

type booted struct {
	fleet.Controller
	step func()
}

func (b *booted) Step(ctx context.Context, env fleet.Env) (*fleet.Desired, error) {
	b.step()
	return b.Controller.Step(ctx, env)
}
