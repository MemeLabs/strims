// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"math"
	"math/rand/v2"
	"strings"
	"testing"
	"time"
)

// synthetic is runs of a relay sweep whose bad shares are truth's
// delivery model's plus noise of sd.
func synthetic(t *testing.T, truth Swarm, sd float64) []Point {
	return syntheticAt(t, truth, sd, []float64{120, 160, 200, 240, 280, 340, 420, 520, 650, 800}, 1)
}

// syntheticAt is synthetic's runs at relay capacities levels, its noise
// from seed.
func syntheticAt(t *testing.T, truth Swarm, sd float64, levels []float64, seed uint64) []Point {
	t.Helper()
	p := newProbe(truth)
	r := rand.New(rand.NewPCG(seed, 2))
	var ps []Point
	for _, relay := range []string{"new-york", "dallas", "london", "tokyo", "singapore"} {
		for _, mbps := range levels {
			c := Cell{Audience: "new-york", Relay: relay, RelayMbps: mbps, ViewerUpMbps: 4, SeedUpMbps: 20, Viewers: 100, BitrateMbps: 4.194304}
			slack, got, err := p.at(c)
			if err != nil {
				t.Fatal(err)
			}
			share := 1.0
			if !truth.short(got) {
				share = truth.stallShare(slack)
			}
			for seed := 1; seed <= 8; seed++ {
				bad := min(max(share+sd*r.NormFloat64(), 0), 1)
				ps = append(ps, Point{Cell: c, Seed: seed, Minutes: 150, Bad: 150 * bad})
			}
		}
	}
	return ps
}

// baseSwarm is the week scenario's swarm knobs with the supply terms
// and shortfall the synthetic sweeps' levels were chosen for, and a
// stall curve without a tail.
func baseSwarm(t *testing.T) Swarm {
	t.Helper()
	sc, err := LoadScenario("week")
	if err != nil {
		t.Fatal(err)
	}
	sw := sc.Swarm
	sw.UplinkUse, sw.RelayUse, sw.Shortfall = 0.5, 1, 0.02
	sw.Stall.Tail.Share = 0
	return sw
}

func TestFitSwarmRecoversItsModel(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.0, 0.05, 300*time.Millisecond
	f, err := FitSwarm(sw, synthetic(t, truth, 0.03), FitOptions{Boots: 40, Seed: 7, HoldShortfall: true, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	if math.Abs(f.Knee-1) > 0.03 || math.Abs(f.Width-0.05) > 0.015 || math.Abs(f.EtaRTT.Seconds()-0.3) > 0.06 {
		t.Errorf("fit knee %.3f width %.4f eta %v, truth 1, 0.05, 300ms", f.Knee, f.Width, f.EtaRTT)
	}
	if f.KneeCI[0] > 1 || f.KneeCI[1] < 1 || f.EtaRTTCI[0] > 300*time.Millisecond || f.EtaRTTCI[1] < 300*time.Millisecond {
		t.Errorf("intervals knee %v eta %v miss the truth", f.KneeCI, f.EtaRTTCI)
	}
	if f.RMSE > 0.02 {
		t.Errorf("rmse %.4f", f.RMSE)
	}
	if len(f.Rows) != 5 {
		t.Fatalf("%d rows", len(f.Rows))
	}
	for _, r := range f.Rows {
		if math.IsNaN(r.Eta) || math.Abs(r.Eta-r.EtaFit) > 0.05 {
			t.Errorf("%s at %v: knee %.0f Mbit/s, eta %.3f by its knee, %.3f fitted", r.Relay, r.RTT, r.KneeMbps, r.Eta, r.EtaFit)
		}
	}
	if f.Rows[0].Relay != "new-york" || f.Rows[0].Eta != 1 {
		t.Errorf("first row %s eta %v, want the nearest at 1", f.Rows[0].Relay, f.Rows[0].Eta)
	}
}

func TestFitSwarmSeesNoPenalty(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.1, 0.04, maxEta
	f, err := FitSwarm(sw, synthetic(t, truth, 0.02), FitOptions{Seed: 7, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	if f.EtaRTT < 30*time.Second {
		t.Errorf("fit eta %v where paths carry as well at any distance", f.EtaRTT)
	}
}

func TestFitSwarmHoldsEta(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.0, 0.05, 300*time.Millisecond
	held := sw
	held.EtaRTT = truth.EtaRTT
	f, err := FitSwarm(held, synthetic(t, truth, 0.03), FitOptions{Boots: 20, Seed: 7, HoldEta: true, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	if f.EtaRTT != truth.EtaRTT || f.EtaRTTCI != [2]time.Duration{truth.EtaRTT, truth.EtaRTT} {
		t.Errorf("held eta %v %v, want %v", f.EtaRTT, f.EtaRTTCI, truth.EtaRTT)
	}
	if math.Abs(f.Knee-1) > 0.03 || math.Abs(f.Width-0.05) > 0.015 {
		t.Errorf("fit knee %.3f width %.4f, truth 1, 0.05", f.Knee, f.Width)
	}
}

func TestFitSwarmRecoversShortfall(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT, truth.Shortfall = 0.9, 0.05, 300*time.Millisecond, 0.1
	levels := []float64{40, 60, 80, 100, 120, 160, 200, 240, 280, 340, 420, 520, 650, 800}
	f, err := FitSwarm(sw, syntheticAt(t, truth, 0.02, levels, 1), FitOptions{Boots: 20, Seed: 7, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	short := 0
	for _, c := range f.Cells {
		if c.Short != truth.short(c.Got) {
			t.Errorf("%s at %g Mbit/s gets %.4f: short %v, truth's %v", c.Relay, c.RelayMbps, c.Got, c.Short, !c.Short)
		}
		if c.Short {
			short++
		}
	}
	if short == 0 || short == len(f.Cells) {
		t.Errorf("%d of %d cells short", short, len(f.Cells))
	}
	if math.Abs(f.Shortfall-0.1) > 0.01 {
		t.Errorf("fit shortfall %.4f %v, truth 0.1", f.Shortfall, f.ShortfallCI)
	}
	held, err := FitSwarm(sw, syntheticAt(t, truth, 0.02, levels, 1), FitOptions{Seed: 7, HoldShortfall: true, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	if held.Shortfall != sw.Shortfall {
		t.Errorf("held shortfall %v, want %v", held.Shortfall, sw.Shortfall)
	}
}

func TestFitSwarmRecoversTail(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.0, 0.05, 300*time.Millisecond
	truth.Stall.Tail.Share, truth.Stall.Tail.Knee, truth.Stall.Tail.Width = 0.15, 1.5, 0.15
	levels := []float64{120, 160, 200, 240, 280, 340, 420, 520, 650, 800, 1000, 1300}
	f, err := FitSwarm(sw, syntheticAt(t, truth, 0.01, levels, 1), FitOptions{Boots: 20, Seed: 7, HoldShortfall: true})
	if err != nil {
		t.Fatal(err)
	}
	if math.Abs(f.Knee-1) > 0.03 || math.Abs(f.Tail.Share-0.15) > 0.04 || math.Abs(f.Tail.Knee-1.5) > 0.15 {
		t.Errorf("fit knee %.3f tail %+v, truth 1 and {0.15 1.5 0.15}", f.Knee, f.Tail)
	}
	held, err := FitSwarm(sw, syntheticAt(t, truth, 0.01, levels, 1), FitOptions{Seed: 7, HoldShortfall: true, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	if held.Tail != (Tail{sw.Stall.Tail.Share, sw.Stall.Tail.Knee, sw.Stall.Tail.Width}) {
		t.Errorf("held tail %+v, want the swarm's", held.Tail)
	}
	if held.RMSE < 2*f.RMSE {
		t.Errorf("rmse %.4f with the tail fitted, %.4f with another held", f.RMSE, held.RMSE)
	}
}

func TestHoldPredictsUnseenCells(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.0, 0.05, 300*time.Millisecond
	f, err := FitSwarm(sw, synthetic(t, truth, 0.03), FitOptions{Boots: 40, Seed: 7, HoldShortfall: true, HoldTail: true})
	if err != nil {
		t.Fatal(err)
	}
	levels := []float64{180, 260, 300, 380, 460}
	// Cells the curve's tails pin, whose clamped noise no band holds, aside.
	mid := func(h HeldCell) bool { return h.Predicted > 0.05 && h.Predicted < 0.95 }
	held, err := f.Hold(sw, syntheticAt(t, truth, 0.03, levels, 3), 9)
	if err != nil {
		t.Fatal(err)
	}
	n := 0
	for _, h := range held {
		if !mid(h) {
			continue
		}
		n++
		if !h.Within() {
			t.Errorf("%s at %g Mbit/s: observed %.3f %v, predicted %.3f %v", h.Relay, h.RelayMbps, h.Observed, h.ObservedCI, h.Predicted, h.Band)
		}
	}
	if n < 4 {
		t.Fatalf("%d held cells on the curve", n)
	}
	if e := HeldRMSE(held); e > 2*f.RMSE {
		t.Errorf("held rmse %.4f, the fit's %.4f", e, f.RMSE)
	}
	shifted := truth
	shifted.Stall.Knee = 1.15
	held, err = f.Hold(sw, syntheticAt(t, shifted, 0.03, levels, 3), 9)
	if err != nil {
		t.Fatal(err)
	}
	missed := 0
	for _, h := range held {
		if mid(h) && !h.Within() {
			missed++
		}
	}
	if e := HeldRMSE(held); e < 2*f.RMSE {
		t.Errorf("held rmse %.4f of a knee 0.15 off, the fit's %.4f", e, f.RMSE)
	}
	if missed < n/2 {
		t.Errorf("%d of the cells on the curve outside the bands of a fit to a knee 0.15 below theirs", missed)
	}
}

func TestReadPoints(t *testing.T) {
	const p = `{"audience":"new-york","relay":"london","relay_mbps":50,"viewer_up_mbps":4,"seed_up_mbps":20,"viewers":100,"bitrate_mbps":4.194304,"seed":3,"minutes":150,"bad":12}`
	for _, in := range []string{"[" + p + "," + p + "]", p + "\n" + p + "\n"} {
		ps, err := ReadPoints(strings.NewReader(in))
		if err != nil {
			t.Fatal(err)
		}
		if len(ps) != 2 || ps[1].Relay != "london" || ps[1].RelayMbps != 50 || ps[1].Seed != 3 || ps[1].Bad != 12 {
			t.Errorf("read %+v", ps)
		}
	}
}
