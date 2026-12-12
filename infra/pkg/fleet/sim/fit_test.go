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
	t.Helper()
	p := newProbe(truth)
	r := rand.New(rand.NewPCG(1, 2))
	var ps []Point
	for _, relay := range []string{"new-york", "dallas", "london", "tokyo", "singapore"} {
		for _, mbps := range []float64{120, 160, 200, 240, 280, 340, 420, 520, 650, 800} {
			c := Cell{Audience: "new-york", Relay: relay, RelayMbps: mbps, ViewerUpMbps: 4, SeedUpMbps: 20, Viewers: 100, BitrateMbps: 4.194304}
			slack, short, err := p.at(c)
			if err != nil {
				t.Fatal(err)
			}
			share := 1.0
			if !short {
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

func baseSwarm(t *testing.T) Swarm {
	t.Helper()
	sc, err := LoadScenario("week")
	if err != nil {
		t.Fatal(err)
	}
	return sc.Swarm
}

func TestFitSwarmRecoversItsModel(t *testing.T) {
	sw := baseSwarm(t)
	truth := sw
	truth.Stall.Knee, truth.Stall.Width, truth.EtaRTT = 1.0, 0.05, 300*time.Millisecond
	f, err := FitSwarm(sw, synthetic(t, truth, 0.03), 40, 7)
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
	f, err := FitSwarm(sw, synthetic(t, truth, 0.02), 0, 7)
	if err != nil {
		t.Fatal(err)
	}
	if f.EtaRTT < 30*time.Second {
		t.Errorf("fit eta %v where paths carry as well at any distance", f.EtaRTT)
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
