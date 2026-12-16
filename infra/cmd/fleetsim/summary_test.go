// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"bytes"
	"math"
	"strings"
	"testing"
)

// TestSummaryReadsRuns reads a run back from its directory, once however
// often a directory is given, with the scorecard's cost and score.
func TestSummaryReadsRuns(t *testing.T) {
	out := t.TempDir()
	rs, err := runAll(runFlags{scenario: "week", seeds: "1", days: 0.1, out: out, jobs: 1}, []string{"static"})
	if err != nil {
		t.Fatal(err)
	}
	gs, err := summarize([]string{out, out})
	if err != nil {
		t.Fatal(err)
	}
	if len(gs) != 1 || len(gs[0].runs) != 1 {
		t.Fatalf("groups %+v", gs)
	}
	r, want := gs[0].runs[0], rs[0]
	if math.Abs(r.cost()-want.Cost.Total().Amount) > 1e-6 || math.Abs(r.job.Row.Score-want.Score) > 1e-6 {
		t.Errorf("cost %v score %v, want %v %v", r.cost(), r.job.Row.Score, want.Cost.Total().Amount, want.Score)
	}
	hours := 0.0
	for _, h := range r.planHours {
		hours += h
	}
	if r.demandTB <= 0 || r.relayTB <= 0 || hours <= 0 || len(r.bills) == 0 {
		t.Errorf("demand %v TB relay %v TB, %v relay-hours, bills %+v", r.demandTB, r.relayTB, hours, r.bills)
	}
	var daily float64
	for _, d := range r.daily {
		for _, x := range d {
			daily += x.egress / 1e12
		}
	}
	if r.days <= 0 || math.Abs(daily-r.relayTB) > 1e-6+1e-6*r.relayTB {
		t.Errorf("%v days, %v TB by hour of the day, want the relays' %v TB", r.days, daily, r.relayTB)
	}
	var b bytes.Buffer
	printSummary(&b, gs)
	if s := b.String(); !strings.Contains(s, "week@0.1d") || !strings.Contains(s, "seed 1: demand") {
		t.Errorf("summary:\n%s", s)
	}
}
