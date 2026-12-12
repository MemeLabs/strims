// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package demand

import (
	"bytes"
	"math"
	"reflect"
	"slices"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

var monday = time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC)

func week() Params {
	p := Params{Start: monday, Days: 7, Tick: time.Minute}
	p.Channels.Count = 400
	p.Channels.PeakViewers = Spread{Median: 20, Sigma: 1.6}
	p.Channels.SessionsPerWeek = 4
	p.Channels.StartHour.Mean, p.Channels.StartHour.SD = 19, 2
	p.Channels.DurationHours = Spread{Median: 3, Sigma: 0.5}
	p.Channels.HomeShare = 0.6
	p.Channels.CloudIngress = 0.3
	p.Channels.Bitrates = []Bitrate{{2.5, 3}, {4.5, 4}, {6, 3}}
	p.Viewers = Viewers{SessionMinutes: Spread{Median: 25, Sigma: 1}, RampMinutes: 10, BrowserShare: 0.85, DiurnalFloor: 0.15, PeakHour: 21}
	p.Raids = Raids{Probability: 0.3, Share: 0.5}
	return p
}

// event is a trace of events alone.
func event(days float64, floor float64, events ...Event) Params {
	p := week()
	p.Days = days
	p.Channels.Count = 0
	p.Viewers.DiurnalFloor = floor
	p.Raids = Raids{}
	p.Events = events
	return p
}

func TestDeterministic(t *testing.T) {
	a, err := Generate(week(), 1)
	if err != nil {
		t.Fatal(err)
	}
	b, _ := Generate(week(), 1)
	c, _ := Generate(week(), 2)
	if !reflect.DeepEqual(a, b) {
		t.Error("one seed gave two traces")
	}
	if reflect.DeepEqual(a, c) {
		t.Error("two seeds gave one trace")
	}
}

func TestViewersAreConserved(t *testing.T) {
	tr, _ := Generate(week(), 3)
	n := map[Cohort]int{}
	var peak, joins int
	for k, s := range tr.Steps {
		for _, c := range s.Leaves {
			if n[c.Cohort] -= c.N; n[c.Cohort] < 0 {
				t.Fatalf("tick %d: %+v below zero", k, c.Cohort)
			}
		}
		for _, c := range s.Joins {
			st := tr.Streams[c.Stream]
			if k < st.Start || k >= st.End {
				t.Fatalf("tick %d: join to stream %d live in [%d, %d)", k, c.Stream, st.Start, st.End)
			}
			n[c.Cohort] += c.N
			joins += c.N
		}
		var all int
		for _, v := range n {
			all += v
		}
		peak = max(peak, all)
	}
	for c, v := range n {
		if v != 0 {
			t.Errorf("%+v ends with %d viewers", c, v)
		}
	}
	t.Logf("%d streams, %d joins, peak %d viewers", len(tr.Streams), joins, peak)
	if peak < 1000 || peak > 20000 {
		t.Errorf("peak %d viewers", peak)
	}
}

func TestJSONLRoundTrip(t *testing.T) {
	p := week()
	p.Days = 1
	tr, _ := Generate(p, 4)
	var b bytes.Buffer
	if err := tr.WriteJSONL(&b); err != nil {
		t.Fatal(err)
	}
	back, err := ReadJSONL(&b)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(tr.Streams, back.Streams) || len(tr.Steps) != len(back.Steps) {
		t.Fatal("streams differ")
	}
	for k := range tr.Steps {
		if len(tr.Steps[k].Joins)+len(back.Steps[k].Joins) > 0 && !reflect.DeepEqual(tr.Steps[k], back.Steps[k]) {
			t.Fatalf("tick %d differs", k)
		}
	}
}

func TestPopularity(t *testing.T) {
	p := week()
	p.Channels.Count = 2000
	p.Days = 1
	tr, _ := Generate(p, 5)
	seen := map[int]bool{}
	var logs []float64
	for _, s := range tr.Streams {
		if !seen[s.Channel] {
			seen[s.Channel] = true
			logs = append(logs, math.Log(s.PeakViewers))
		}
	}
	slices.Sort(logs)
	med := math.Exp(logs[len(logs)/2])
	var m, v float64
	for _, l := range logs {
		m += l / float64(len(logs))
	}
	for _, l := range logs {
		v += (l - m) * (l - m) / float64(len(logs))
	}
	if math.Abs(med-20)/20 > 0.15 || math.Abs(math.Sqrt(v)-1.6) > 0.15 {
		t.Errorf("peaks: median %v, sigma %v", med, math.Sqrt(v))
	}
}

func TestConcurrencyAndDiurnalPeak(t *testing.T) {
	flat := event(2, 1, Event{Hours: 48, Home: "london", PeakViewers: 2000, HomeShare: 1, BitrateMbps: 4})
	tr, _ := Generate(flat, 6)
	load := Rollup(tr)
	var sum float64
	var n int
	for k := len(load) / 2; k < len(load)-1; k++ {
		for _, v := range load[k].Viewers {
			sum += float64(v)
		}
		n++
	}
	if m := sum / float64(n); math.Abs(m-2000)/2000 > 0.1 {
		t.Errorf("mean viewers %v, want 2000", m)
	}

	daily := event(3, 0.1, Event{Hours: 72, Home: "london", PeakViewers: 2000, HomeShare: 1, BitrateMbps: 4})
	tr, _ = Generate(daily, 7)
	var byHour [24]float64
	for k, l := range Rollup(tr)[:tr.Ticks()] {
		byHour[tr.Time(k).Hour()] += float64(l.Viewers[geo.London])
	}
	best := 0
	for h := range byHour {
		if byHour[h] > byHour[best] {
			best = h
		}
	}
	if best < 20 || best > 23 {
		t.Errorf("London peaks at %d:00 UTC: %v", best, byHour)
	}
}

func TestRaids(t *testing.T) {
	p := event(1, 1,
		Event{Hours: 2, Home: "london", PeakViewers: 500, HomeShare: 1, BitrateMbps: 4},
		Event{Hours: 4, Home: "london", PeakViewers: 100, HomeShare: 1, BitrateMbps: 4})
	p.Raids = Raids{Probability: 1, Share: 1}
	tr, _ := Generate(p, 8)
	a, b := tr.Streams[0], tr.Streams[1]
	if a.End > b.End {
		a, b = b, a
	}
	var left, joined int
	for _, c := range tr.Steps[a.End].Leaves {
		if c.Stream == a.ID {
			left += c.N
		}
	}
	for _, c := range tr.Steps[a.End].Joins {
		if c.Stream == b.ID {
			joined += c.N
		}
	}
	if left < 300 || joined < left {
		t.Errorf("%d left the raiding stream, %d joined the raided", left, joined)
	}
}
