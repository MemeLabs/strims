// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package demand

import (
	"cmp"
	"fmt"
	"math"
	"math/rand/v2"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/draw"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Params are a synthetic demand's knobs.
type Params struct {
	Start    time.Time     `yaml:"start"`
	Days     float64       `yaml:"days"`
	Tick     time.Duration `yaml:"tick"`
	Channels Channels      `yaml:"channels"`
	Viewers  Viewers       `yaml:"viewers"`
	Raids    Raids         `yaml:"raids"`
	Events   []Event       `yaml:"events"`
}

// Spread is a lognormal draw's median and log-scale sigma.
type Spread struct {
	Median float64 `yaml:"median"`
	Sigma  float64 `yaml:"sigma"`
}

// Channels are the streamers.
type Channels struct {
	Count           int     `yaml:"count"`
	PeakViewers     Spread  `yaml:"peak_viewers"`
	SessionsPerWeek float64 `yaml:"sessions_per_week"`
	// StartHour is the local hour streams start at: a normal draw.
	StartHour struct {
		Mean float64 `yaml:"mean"`
		SD   float64 `yaml:"sd"`
	} `yaml:"start_hour"`
	DurationHours Spread `yaml:"duration_hours"`
	// HomeShare is the share of a channel's audience in its home region.
	HomeShare float64 `yaml:"home_share"`
	// CloudIngress is the share of channels pushing to a relay.
	CloudIngress float64   `yaml:"cloud_ingress"`
	Bitrates     []Bitrate `yaml:"bitrates"`
}

// Bitrate is a rung of the bitrate ladder and its weight.
type Bitrate struct {
	Mbps   float64 `yaml:"mbps"`
	Weight float64 `yaml:"weight"`
}

// Viewers are how viewers come and go.
type Viewers struct {
	SessionMinutes Spread `yaml:"session_minutes"`
	// RampMinutes is the time constant of a stream's audience growth.
	RampMinutes  float64 `yaml:"ramp_minutes"`
	BrowserShare float64 `yaml:"browser_share"`
	// DiurnalFloor is the audience at its local low over its local peak.
	DiurnalFloor float64 `yaml:"diurnal_floor"`
	PeakHour     float64 `yaml:"peak_hour"`
}

// Raids are viewers following a stream's end to another live stream.
type Raids struct {
	Probability float64 `yaml:"probability"`
	Share       float64 `yaml:"share"`
}

// Event is a scheduled stream beside the channels' schedules.
type Event struct {
	// At is the offset from Params.Start.
	At          time.Duration `yaml:"at"`
	Hours       float64       `yaml:"hours"`
	Home        string        `yaml:"home"`
	Cloud       bool          `yaml:"cloud_ingress"`
	PeakViewers float64       `yaml:"peak_viewers"`
	HomeShare   float64       `yaml:"home_share"`
	RampMinutes float64       `yaml:"ramp_minutes"`
	BitrateMbps float64       `yaml:"bitrate_mbps"`
}

// Validate refuses params Generate can't use.
func (p *Params) Validate() error {
	switch {
	case p.Tick <= 0:
		return fmt.Errorf("demand: tick %v", p.Tick)
	case p.Days <= 0:
		return fmt.Errorf("demand: days %v", p.Days)
	case p.Channels.Count > 0 && len(p.Channels.Bitrates) == 0:
		return fmt.Errorf("demand: no bitrates")
	case p.Viewers.SessionMinutes.Median <= 0:
		return fmt.Errorf("demand: session median %v", p.Viewers.SessionMinutes.Median)
	}
	for _, e := range p.Events {
		if _, ok := geo.CityNamed(e.Home); !ok {
			return fmt.Errorf("demand: event home %q", e.Home)
		}
	}
	return nil
}

type gen struct {
	p       Params
	r       *rand.Rand
	ticks   int
	streams []Stream
	share   [][]float64
	classes []Class
	classT  draw.Table
	joins   map[tickCohort]int
	leaves  map[tickCohort]int
	// atEnd are each stream's viewers still there at its end.
	atEnd []map[Cohort]int
}

type tickCohort struct {
	tick int
	Cohort
}

// Generate draws a trace from p under seed.
func Generate(p Params, seed uint64) (*Trace, error) {
	if err := p.Validate(); err != nil {
		return nil, err
	}
	g := &gen{
		p:      p,
		r:      draw.Stream(seed, "demand"),
		ticks:  int(math.Ceil(p.Days * 24 * float64(time.Hour) / float64(p.Tick))),
		joins:  map[tickCohort]int{},
		leaves: map[tickCohort]int{},
	}
	var cw []float64
	for _, a := range geo.Residential {
		for _, c := range []Client{Browser, Native} {
			share := p.Viewers.BrowserShare
			if c == Native {
				share = 1 - share
			}
			g.classes = append(g.classes, Class{Access: a.Value, Client: c})
			cw = append(cw, float64(a.Weight)*share)
		}
	}
	g.classT = draw.NewTable(cw)
	g.schedule()
	g.atEnd = make([]map[Cohort]int, len(g.streams))
	for i := range g.streams {
		g.atEnd[i] = map[Cohort]int{}
		g.arrivals(i)
	}
	g.raid()
	return g.trace(), nil
}

// audience is a channel's viewers' share by city.
func audience(home geo.City, homeShare float64) []float64 {
	s := make([]float64, len(geo.Cities))
	var all, region float64
	for _, w := range geo.GlobalAudience {
		all += float64(w.Weight)
		if w.Value.Region() == home.Region() {
			region += float64(w.Weight)
		}
	}
	for _, w := range geo.GlobalAudience {
		s[w.Value] += (1 - homeShare) * float64(w.Weight) / all
		if w.Value.Region() == home.Region() {
			s[w.Value] += homeShare * float64(w.Weight) / region
		}
	}
	return s
}

func (g *gen) schedule() {
	p := g.p
	var cityW []float64
	for _, w := range geo.GlobalAudience {
		cityW = append(cityW, float64(w.Weight))
	}
	cityT := draw.NewTable(cityW)
	var bw []float64
	for _, b := range p.Channels.Bitrates {
		bw = append(bw, b.Weight)
	}
	bitT := draw.NewTable(bw)
	var aw []float64
	for _, a := range geo.Residential {
		aw = append(aw, float64(a.Weight))
	}
	accessT := draw.NewTable(aw)
	horizon := time.Duration(g.ticks) * p.Tick

	// Sessions fall on the UTC days from the one before the start, for
	// streams already live, to the one the run ends in.
	first := p.Start.UTC().Truncate(24 * time.Hour).Add(-24 * time.Hour)
	days := int(math.Ceil(p.Start.Add(horizon).Sub(first).Hours() / 24))
	var streams []Stream
	var shares [][]float64
	for ch := range p.Channels.Count {
		home := geo.GlobalAudience[cityT.Pick(g.r)].Value
		peak := draw.LogNormal(g.r, p.Channels.PeakViewers.Median, p.Channels.PeakViewers.Sigma)
		ingress := HomeSeed
		if g.r.Float64() < p.Channels.CloudIngress {
			ingress = CloudIngress
		}
		bitrate := p.Channels.Bitrates[bitT.Pick(g.r)].Mbps
		seedUp := g.seedUplink(accessT, bitrate)
		share := audience(home, p.Channels.HomeShare)
		var taken [][2]time.Duration
		n := draw.Poisson(g.r, p.Channels.SessionsPerWeek*float64(days)/7)
		for range n {
			day := first.Add(time.Duration(g.r.IntN(days)) * 24 * time.Hour)
			hour := p.Channels.StartHour.Mean + p.Channels.StartHour.SD*g.r.NormFloat64()
			at := day.Add(time.Duration(hour*float64(time.Hour)) - home.UTCOffset()).Sub(p.Start)
			dur := time.Duration(draw.LogNormal(g.r, p.Channels.DurationHours.Median, p.Channels.DurationHours.Sigma) * float64(time.Hour))
			end := min(at+dur, horizon)
			at = max(at, 0)
			if end <= at || slices.ContainsFunc(taken, func(s [2]time.Duration) bool { return at < s[1] && s[0] < end }) {
				continue
			}
			taken = append(taken, [2]time.Duration{at, end})
			streams = append(streams, Stream{
				Channel: ch, Home: home, Ingress: ingress, SeedUpMbps: seedUp, BitrateMbps: bitrate, PeakViewers: peak,
				Start: int(at / p.Tick), End: max(int(at/p.Tick)+1, int(end/p.Tick)),
			})
			shares = append(shares, share)
		}
	}
	for i, e := range p.Events {
		home, _ := geo.CityNamed(e.Home)
		ingress := HomeSeed
		if e.Cloud {
			ingress = CloudIngress
		}
		start := int(e.At / p.Tick)
		end := min(g.ticks, start+max(1, int(time.Duration(e.Hours*float64(time.Hour))/p.Tick)))
		if start >= g.ticks {
			continue
		}
		streams = append(streams, Stream{
			Channel: p.Channels.Count + i, Home: home, Ingress: ingress, SeedUpMbps: geo.Fiber.UpMbps(),
			BitrateMbps: e.BitrateMbps, PeakViewers: e.PeakViewers, Start: start, End: end,
		})
		shares = append(shares, audience(home, e.HomeShare))
	}
	idx := make([]int, len(streams))
	for i := range idx {
		idx[i] = i
	}
	slices.SortStableFunc(idx, func(a, b int) int {
		return cmp.Or(cmp.Compare(streams[a].Start, streams[b].Start), cmp.Compare(streams[a].Channel, streams[b].Channel))
	})
	for id, i := range idx {
		s := streams[i]
		s.ID = id
		g.streams = append(g.streams, s)
		g.share = append(g.share, shares[i])
	}
}

// seedUplink draws a home seed's uplink among the residential accesses
// with at least twice the bitrate.
func (g *gen) seedUplink(t draw.Table, bitrate float64) float64 {
	for range 64 {
		if up := geo.Residential[t.Pick(g.r)].Value.UpMbps(); up >= 2*bitrate {
			return up
		}
	}
	return geo.Fiber.UpMbps()
}

// diurnal is the audience at a local hour over its daily peak.
func (g *gen) diurnal(hour float64) float64 {
	f := g.p.Viewers.DiurnalFloor
	return f + (1-f)*(1+math.Cos(2*math.Pi*(hour-g.p.Viewers.PeakHour)/24))/2
}

func (g *gen) ramp(s *Stream, tick int, rampMinutes float64) float64 {
	if rampMinutes <= 0 {
		return 1
	}
	age := float64(tick-s.Start) * g.p.Tick.Minutes()
	return 1 - math.Exp(-(age+g.p.Tick.Minutes()/2)/rampMinutes)
}

func (g *gen) meanSession() float64 {
	s := g.p.Viewers.SessionMinutes
	return s.Median * math.Exp(s.Sigma*s.Sigma/2)
}

// arrivals draws stream i's viewers.
func (g *gen) arrivals(i int) {
	s := &g.streams[i]
	ramp := g.p.Viewers.RampMinutes
	if s.Channel >= g.p.Channels.Count {
		ramp = g.p.Events[s.Channel-g.p.Channels.Count].RampMinutes
	}
	perTick := g.p.Tick.Minutes() / g.meanSession()
	for k := s.Start; k < s.End; k++ {
		at := g.p.Start.Add(time.Duration(k) * g.p.Tick).UTC()
		utcHour := float64(at.Hour()) + float64(at.Minute())/60
		rampK := g.ramp(s, k, ramp)
		for _, c := range geo.Cities {
			sh := g.share[i][c]
			if sh == 0 {
				continue
			}
			hour := math.Mod(utcHour+c.UTCOffset().Hours()+24, 24)
			n := draw.Poisson(g.r, s.PeakViewers*sh*rampK*g.diurnal(hour)*perTick)
			for range n {
				g.add(s, k, c, g.classes[g.classT.Pick(g.r)])
			}
		}
	}
}

// add is a viewer of s in c of cl joining at tick k.
func (g *gen) add(s *Stream, k int, c geo.City, cl Class) {
	session := time.Duration(draw.LogNormal(g.r, g.p.Viewers.SessionMinutes.Median, g.p.Viewers.SessionMinutes.Sigma) * float64(time.Minute))
	leave := k + max(1, int(math.Ceil(float64(session)/float64(g.p.Tick))))
	co := Cohort{Stream: s.ID, City: c, Class: cl}
	if leave >= s.End {
		leave = s.End
		g.atEnd[s.ID][co]++
	}
	g.joins[tickCohort{k, co}]++
	g.leaves[tickCohort{leave, co}]++
}

// raid moves a share of the viewers at a raiding stream's end to a live
// stream, in order of the streams' ends.
func (g *gen) raid() {
	if g.p.Raids.Probability <= 0 {
		return
	}
	order := make([]int, len(g.streams))
	for i := range order {
		order[i] = i
	}
	slices.SortStableFunc(order, func(a, b int) int { return cmp.Compare(g.streams[a].End, g.streams[b].End) })
	for _, i := range order {
		s := &g.streams[i]
		if g.r.Float64() >= g.p.Raids.Probability {
			continue
		}
		var targets []int
		var w []float64
		for j := range g.streams {
			t := &g.streams[j]
			if j != i && t.Start <= s.End && s.End < t.End {
				targets = append(targets, j)
				w = append(w, t.PeakViewers)
			}
		}
		if len(targets) == 0 {
			continue
		}
		to := &g.streams[targets[draw.NewTable(w).Pick(g.r)]]
		for _, co := range sortedCohorts(g.atEnd[i]) {
			for range g.atEnd[i][co] {
				if g.r.Float64() < g.p.Raids.Share {
					g.add(to, s.End, co.City, co.Class)
				}
			}
		}
	}
}

func sortedCohorts(m map[Cohort]int) []Cohort {
	var cs []Cohort
	for c := range m {
		cs = append(cs, c)
	}
	slices.SortFunc(cs, compareCohorts)
	return cs
}

func compareCohorts(a, b Cohort) int {
	return cmp.Or(cmp.Compare(a.Stream, b.Stream), cmp.Compare(a.City, b.City),
		cmp.Compare(a.Class.Access, b.Class.Access), cmp.Compare(a.Class.Client, b.Class.Client))
}

func (g *gen) trace() *Trace {
	t := &Trace{Start: g.p.Start, Tick: g.p.Tick, Streams: g.streams, Steps: make([]Step, g.ticks+1)}
	for tc, n := range g.joins {
		t.Steps[tc.tick].Joins = append(t.Steps[tc.tick].Joins, Count{tc.Cohort, n})
	}
	for tc, n := range g.leaves {
		t.Steps[tc.tick].Leaves = append(t.Steps[tc.tick].Leaves, Count{tc.Cohort, n})
	}
	byCohort := func(a, b Count) int { return compareCohorts(a.Cohort, b.Cohort) }
	for k := range t.Steps {
		slices.SortFunc(t.Steps[k].Joins, byCohort)
		slices.SortFunc(t.Steps[k].Leaves, byCohort)
	}
	return t
}
