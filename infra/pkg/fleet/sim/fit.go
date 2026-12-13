// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"bytes"
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"math/rand/v2"
	"runtime"
	"slices"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Cell is a swarm of strims-sim's wan_relay: native viewers in one city,
// their seed at home there, and one relay.
type Cell struct {
	Audience     string  `json:"audience"`
	Relay        string  `json:"relay"`
	RelayMbps    float64 `json:"relay_mbps"`
	ViewerUpMbps float64 `json:"viewer_up_mbps"`
	SeedUpMbps   float64 `json:"seed_up_mbps"`
	Viewers      int     `json:"viewers"`
	BitrateMbps  float64 `json:"bitrate_mbps"`
}

// Point is a run of a cell: its viewers' steady minutes, and those bad.
type Point struct {
	Cell
	Seed    int     `json:"seed"`
	Minutes float64 `json:"minutes"`
	Bad     float64 `json:"bad"`
}

// ReadPoints reads points as a JSON array or as JSON lines.
func ReadPoints(r io.Reader) ([]Point, error) {
	b, err := io.ReadAll(r)
	if err != nil {
		return nil, err
	}
	var ps []Point
	if t := bytes.TrimSpace(b); len(t) > 0 && t[0] == '[' {
		return ps, json.Unmarshal(t, &ps)
	}
	d := json.NewDecoder(bytes.NewReader(b))
	for {
		var p Point
		if err := d.Decode(&p); errors.Is(err, io.EOF) {
			return ps, nil
		} else if err != nil {
			return nil, err
		}
		ps = append(ps, p)
	}
}

// probe runs the delivery model for a cell's one tick.
type probe struct{ s *Sim }

func newProbe(sw Swarm) *probe {
	s := &Sim{sc: &Scenario{Swarm: sw}, tick: time.Minute}
	s.etaTable()
	return &probe{s}
}

// at is a cell's slack and the share of the stream its viewers get.
func (p *probe) at(c Cell) (slack, got float64, err error) {
	aud, ok := geo.CityNamed(c.Audience)
	if !ok {
		return 0, 0, fmt.Errorf("sim: no city %q", c.Audience)
	}
	rel, ok := geo.CityNamed(c.Relay)
	if !ok {
		return 0, 0, fmt.Errorf("sim: no city %q", c.Relay)
	}
	if c.Viewers < 1 || c.BitrateMbps <= 0 || c.RelayMbps <= 0 {
		return 0, 0, fmt.Errorf("sim: cell %+v has no viewers, stream or relay", c)
	}
	s, sw := p.s, &p.s.sc.Swarm
	a := &account{s: s, snap: cloud.Account{Name: "fit"}}
	relay := &node{a: a, n: cloud.Node{ID: "relay", State: cloud.StateRunning}, place: geo.At(rel), capMbps: c.RelayMbps}
	st := &stream{
		d:        demand.Stream{Home: aud, Ingress: demand.HomeSeed, SeedUpMbps: c.SeedUpMbps, BitrateMbps: c.BitrateMbps},
		assigned: map[fleet.RelayID]*node{relay.id(): relay},
	}
	f := newFlow(st)
	n := float64(c.Viewers)
	up := make([]float64, len(geo.Cities))
	f.n[aud] = n
	up[aud] = n * min(c.ViewerUpMbps*sw.UplinkUse, sw.ViewerUpload.Native*c.BitrateMbps)
	f.upload = up[aud]
	s.peers(f, up)
	alloc, spares := s.allocate([]*flow{f})
	sp := s.source(f, alloc[0], spares[0])
	return sp.slack, sp.got(f, aud), nil
}

// SwarmFit is a swarm model's stall curve, distance penalty and shortfall
// fitted to runs, each with its 95 % interval from refits to the runs
// resampled within their cells.
type SwarmFit struct {
	Knee, Width, Shortfall       float64
	Tail                         Tail
	EtaRTT                       time.Duration
	KneeCI, WidthCI, ShortfallCI [2]float64
	TailCI                       [2]Tail
	EtaRTTCI                     [2]time.Duration
	// RMSE is the error of the cells' bad shares, weighted by minutes.
	RMSE  float64
	Cells []CellFit
	Rows  []RowKnee
	// refits is the resampled runs' fits.
	refits []knobs
}

// Tail is the stall curve's tail: the share of minutes that stall at a
// knee and width of their own.
type Tail struct {
	Share, Knee, Width float64
}

// knobs is a fit's stall curve, distance penalty and shortfall.
type knobs struct {
	knee, width, shortfall float64
	tail                   Tail
	eta                    time.Duration
}

// FitOptions are FitSwarm's: Boots refits to runs resampled from Seed for
// the intervals; HoldEta keeps the swarm's EtaRTT, HoldShortfall its
// Shortfall and HoldTail its stall curve's tail.
type FitOptions struct {
	Boots         int
	Seed          uint64
	HoldEta       bool
	HoldShortfall bool
	HoldTail      bool
}

// Swarm is sw with the fitted knobs.
func (f *SwarmFit) Swarm(sw Swarm) Swarm {
	return knobs{knee: f.Knee, width: f.Width, shortfall: f.Shortfall, tail: f.Tail, eta: f.EtaRTT}.swarm(sw)
}

func (k knobs) swarm(sw Swarm) Swarm {
	sw.Stall.Knee, sw.Stall.Width, sw.EtaRTT, sw.Shortfall = k.knee, k.width, k.eta, k.shortfall
	sw.Stall.Tail.Share, sw.Stall.Tail.Knee, sw.Stall.Tail.Width = k.tail.Share, k.tail.Knee, k.tail.Width
	return sw
}

// CellFit is a cell's runs against the fit.
type CellFit struct {
	Cell
	Runs                int
	Minutes             float64
	Observed, Predicted float64
	Slack, Got          float64
	Short               bool
}

// RowKnee is a relay placement's own knee: the relay capacity at which
// half its viewers' minutes are bad, its runs' and the fit's at the same
// capacities. Eta is its relay's efficiency over the nearest placement's
// of its group as its runs' knees imply it, EtaFit as the fit's do.
type RowKnee struct {
	Cell
	RTT               time.Duration
	KneeMbps, FitMbps float64
	KneeCI            [2]float64
	Eta, EtaFit       float64
}

// cellRuns is a cell's runs.
type cellRuns struct {
	cell Cell
	runs []Point
}

func cellsOf(points []Point) []*cellRuns {
	byCell := map[Cell]*cellRuns{}
	var cs []*cellRuns
	for _, p := range points {
		c, ok := byCell[p.Cell]
		if !ok {
			c = &cellRuns{cell: p.Cell}
			byCell[p.Cell] = c
			cs = append(cs, c)
		}
		c.runs = append(c.runs, p)
	}
	slices.SortFunc(cs, func(a, b *cellRuns) int { return compareCells(a.cell, b.cell) })
	return cs
}

func compareCells(a, b Cell) int {
	return cmp.Or(
		cmp.Compare(a.Audience, b.Audience), cmp.Compare(a.ViewerUpMbps, b.ViewerUpMbps), cmp.Compare(a.Viewers, b.Viewers),
		cmp.Compare(a.BitrateMbps, b.BitrateMbps), cmp.Compare(a.SeedUpMbps, b.SeedUpMbps),
		cmp.Compare(geo.At(cityOrZero(a.Relay)).RTT(geo.At(cityOrZero(a.Audience))), geo.At(cityOrZero(b.Relay)).RTT(geo.At(cityOrZero(b.Audience)))),
		cmp.Compare(a.Relay, b.Relay), cmp.Compare(a.RelayMbps, b.RelayMbps))
}

func cityOrZero(name string) geo.City {
	c, _ := geo.CityNamed(name)
	return c
}

// sample is the cells' observed bad shares and weights: all their runs, or
// a resample of them.
type sample struct {
	obs, w []float64
}

func (cs cellSet) sample(r *rand.Rand) sample {
	s := sample{obs: make([]float64, len(cs)), w: make([]float64, len(cs))}
	var total float64
	for i, c := range cs {
		var mins, bad float64
		for j := range c.runs {
			p := c.runs[j]
			if r != nil {
				p = c.runs[r.IntN(len(c.runs))]
			}
			mins += p.Minutes
			bad += p.Bad
		}
		if mins > 0 {
			s.obs[i] = bad / mins
		}
		s.w[i] = mins
		total += mins
	}
	for i := range s.w {
		s.w[i] /= total
	}
	return s
}

type cellSet []*cellRuns

// model is the cells' slack and share of the stream got at a distance
// penalty.
type model struct {
	slack, got []float64
}

// models computes the cells' slack at EtaRTT values, caching them.
type models struct {
	sw      Swarm
	holdEta bool
	cells   cellSet
	mu      sync.Mutex
	cache   map[time.Duration]*model
}

func (m *models) at(eta time.Duration) (*model, error) {
	m.mu.Lock()
	md, ok := m.cache[eta]
	m.mu.Unlock()
	if ok {
		return md, nil
	}
	sw := m.sw
	sw.EtaRTT = eta
	p := newProbe(sw)
	md = &model{slack: make([]float64, len(m.cells)), got: make([]float64, len(m.cells))}
	for i, c := range m.cells {
		var err error
		if md.slack[i], md.got[i], err = p.at(c.cell); err != nil {
			return nil, err
		}
	}
	m.mu.Lock()
	m.cache[eta] = md
	m.mu.Unlock()
	return md, nil
}

// gap is the shortfall midway between the cells' shares of the stream on
// either side of 1-sf, the one that sorts them as sf does with the most
// margin; sf where no cell lies on one side.
func (md *model) gap(sf float64) float64 {
	lo, hi := math.Inf(-1), math.Inf(1)
	for _, g := range md.got {
		if g < 1-sf {
			lo = max(lo, g)
		} else {
			hi = min(hi, g)
		}
	}
	if math.IsInf(lo, 0) || math.IsInf(hi, 0) {
		return sf
	}
	return 1 - (lo+hi)/2
}

func (md *model) predict(i int, sw *Swarm) float64 {
	if sw.short(md.got[i]) {
		return 1
	}
	return sw.stallShare(md.slack[i])
}

// The fit's search space: knee, log width, unless held log EtaRTT in
// seconds, then unless held the tail: its share as twice the logistic of
// a value, its knee as the knee plus an exponential, and its log width;
// Shortfall, unless held, from shortfalls.
const (
	minWidth = 1e-4
	minEta   = time.Millisecond
	maxEta   = 1e5 * time.Second
)

var shortfalls = []float64{0, 0.01, 0.02, 0.03, 0.05, 0.07, 0.1, 0.15, 0.2, 0.3, 0.5}

// params reads x at shortfall, EtaRTT to 0.1 %, the steps the cells' slack
// is cached at.
func (m *models) params(x []float64, shortfall float64) knobs {
	k := knobs{knee: x[0], width: max(math.Exp(x[1]), minWidth), shortfall: shortfall, eta: m.sw.EtaRTT}
	i := 2
	if !m.holdEta {
		e := math.Exp(math.Round(x[2]*1000)/1000) * float64(time.Second)
		k.eta = time.Duration(min(max(e, float64(minEta)), float64(maxEta)))
		i = 3
	}
	t := m.sw.Stall.Tail
	k.tail = Tail{Share: t.Share, Knee: t.Knee, Width: t.Width}
	if len(x) > i {
		k.tail = Tail{Share: 0.5 / (1 + math.Exp(-x[i])), Knee: k.knee + math.Exp(x[i+1]), Width: max(math.Exp(x[i+2]), minWidth)}
	}
	return k
}

// withTails is x with each of the tails the fit starts from.
func withTails(x []float64) [][]float64 {
	var xs [][]float64
	for _, share := range []float64{0.05, 0.15} {
		for _, off := range []float64{0.2, 0.5} {
			for _, w := range []float64{0.1, 0.25} {
				y := append(slices.Clone(x), math.Log(share/(0.5-share)), math.Log(off), math.Log(w))
				xs = append(xs, y)
			}
		}
	}
	return xs
}

// sse is the minutes-weighted squared error of the cells' bad shares.
func (m *models) sse(x []float64, shortfall float64, s sample) float64 {
	k := m.params(x, shortfall)
	md, err := m.at(k.eta)
	if err != nil {
		return math.Inf(1)
	}
	sw := k.swarm(m.sw)
	var e float64
	for i := range m.cells {
		d := s.obs[i] - md.predict(i, &sw)
		e += s.w[i] * d * d
	}
	return e
}

// start is the best of a grid over the knobs at shortfall.
func (m *models) start(s sample, shortfall float64) ([]float64, error) {
	best, at := math.Inf(1), []float64(nil)
	etas := []time.Duration{m.sw.EtaRTT}
	if !m.holdEta {
		etas = etas[:0]
		for k := 0; k <= 28; k++ {
			etas = append(etas, m.params([]float64{0, 0, math.Log(10) * (-2 + 0.25*float64(k))}, shortfall).eta)
		}
	}
	for _, eta := range etas {
		md, err := m.at(eta)
		if err != nil {
			return nil, err
		}
		sw := m.sw
		sw.Shortfall = shortfall
		for knee := 0.2; knee <= 3; knee += 0.01 {
			for j := 0; j <= 30; j++ {
				sw.Stall.Knee, sw.Stall.Width = knee, math.Pow(10, -3+0.1*float64(j))
				var e float64
				for i := range m.cells {
					d := s.obs[i] - md.predict(i, &sw)
					e += s.w[i] * d * d
				}
				if e < best {
					best, at = e, []float64{knee, math.Log(sw.Stall.Width)}
					if !m.holdEta {
						at = append(at, math.Log(eta.Seconds()))
					}
				}
			}
		}
	}
	return at, nil
}

// settle is x's knobs at shortfall sf, moved to the middle of its gap
// unless held.
func (m *models) settle(x []float64, sf float64, hold bool) (knobs, error) {
	k := m.params(x, sf)
	if hold {
		return k, nil
	}
	md, err := m.at(k.eta)
	if err != nil {
		return k, err
	}
	k.shortfall = md.gap(sf)
	return k, nil
}

// FitSwarm fits sw's stall curve (Knee and Width), distance penalty
// (EtaRTT) and Shortfall to runs, sw's other knobs held, by least squares
// on each cell's bad share weighted by its minutes.
func FitSwarm(sw Swarm, points []Point, o FitOptions) (*SwarmFit, error) {
	cells := cellSet(cellsOf(points))
	if len(cells) < 3 {
		return nil, fmt.Errorf("sim: %d cells, at least 3 needed", len(cells))
	}
	boots := o.Boots
	msw := sw
	if !o.HoldTail {
		// The grid's curve has no tail; the fit adds one.
		msw.Stall.Tail.Share = 0
	}
	m := &models{sw: msw, holdEta: o.HoldEta, cells: cells, cache: map[time.Duration]*model{}}
	all := cells.sample(nil)
	grid := shortfalls
	if o.HoldShortfall {
		grid = []float64{sw.Shortfall}
	}
	// xs is the best knee, width and EtaRTT at each of grid's shortfalls.
	xs := make([][]float64, len(grid))
	best, at := math.Inf(1), 0
	for j, sf := range grid {
		x0, err := m.start(all, sf)
		if err != nil {
			return nil, err
		}
		f := func(x []float64) float64 { return m.sse(x, sf, all) }
		xs[j] = nelderMead(f, x0)
		if !o.HoldTail {
			e := math.Inf(1)
			for _, y0 := range withTails(xs[j]) {
				if y := nelderMead(f, y0); f(y) < e {
					e, xs[j] = f(y), y
				}
			}
		}
		if e := m.sse(xs[j], sf, all); e < best {
			best, at = e, j
		}
	}
	k, err := m.settle(xs[at], grid[at], o.HoldShortfall)
	if err != nil {
		return nil, err
	}
	f := &SwarmFit{Knee: k.knee, Width: k.width, Shortfall: k.shortfall, Tail: k.tail, EtaRTT: k.eta, RMSE: math.Sqrt(best)}

	r := rand.New(rand.NewPCG(o.Seed, 0x5eed))
	samples := make([]sample, boots)
	for b := range samples {
		samples[b] = cells.sample(r)
	}
	f.refits = make([]knobs, boots)
	parallel(boots, func(b int) {
		e, at := math.Inf(1), 0
		ys := make([][]float64, len(grid))
		for j, sf := range grid {
			ys[j] = nelderMead(func(y []float64) float64 { return m.sse(y, sf, samples[b]) }, xs[j])
			if ey := m.sse(ys[j], sf, samples[b]); ey < e {
				e, at = ey, j
			}
		}
		// A cell's slack is cached, so settle errs only where the fit did.
		f.refits[b], _ = m.settle(ys[at], grid[at], o.HoldShortfall)
	})
	if boots > 1 {
		ks, ws, ss, es := make([]float64, boots), make([]float64, boots), make([]float64, boots), make([]float64, boots)
		ts, tk, tw := make([]float64, boots), make([]float64, boots), make([]float64, boots)
		for b, k := range f.refits {
			ks[b], ws[b], ss[b], es[b] = k.knee, k.width, k.shortfall, float64(k.eta)
			ts[b], tk[b], tw[b] = k.tail.Share, k.tail.Knee, k.tail.Width
		}
		f.KneeCI, f.WidthCI, f.ShortfallCI = interval(ks), interval(ws), interval(ss)
		is, ik, iw := interval(ts), interval(tk), interval(tw)
		f.TailCI = [2]Tail{{is[0], ik[0], iw[0]}, {is[1], ik[1], iw[1]}}
		ei := interval(es)
		f.EtaRTTCI = [2]time.Duration{time.Duration(ei[0]), time.Duration(ei[1])}
	}

	md, err := m.at(f.EtaRTT)
	if err != nil {
		return nil, err
	}
	fsw := f.Swarm(sw)
	for i, c := range cells {
		var mins float64
		for _, p := range c.runs {
			mins += p.Minutes
		}
		f.Cells = append(f.Cells, CellFit{
			Cell: c.cell, Runs: len(c.runs), Minutes: mins, Observed: all.obs[i],
			Predicted: md.predict(i, &fsw), Slack: md.slack[i], Got: md.got[i], Short: fsw.short(md.got[i]),
		})
	}
	pred := sample{obs: make([]float64, len(cells)), w: all.w}
	for i, c := range f.Cells {
		pred.obs[i] = c.Predicted
	}
	f.Rows = rowKnees(cells, all, pred, samples)
	return f, nil
}

// HeldCell is a cell the fit didn't see: its runs' bad share against the
// fit's prediction, each with its 95 % interval, the runs' from resampling
// them and the prediction's (Band) from the fit's refits.
type HeldCell struct {
	CellFit
	ObservedCI, Band [2]float64
}

// Within is whether the runs' interval meets the prediction's.
func (h HeldCell) Within() bool {
	return h.ObservedCI[0] <= h.Band[1] && h.Band[0] <= h.ObservedCI[1]
}

// HeldRMSE is the held cells' error, weighted by minutes, as RMSE is the
// fitted cells'.
func HeldRMSE(hs []HeldCell) float64 {
	var e, mins float64
	for _, h := range hs {
		d := h.Observed - h.Predicted
		e += h.Minutes * d * d
		mins += h.Minutes
	}
	if mins == 0 {
		return math.NaN()
	}
	return math.Sqrt(e / mins)
}

// Hold predicts the cells of runs the fit didn't see, with sw's other
// knobs, as many resamples of their runs as the fit had refits.
func (f *SwarmFit) Hold(sw Swarm, points []Point, seed uint64) ([]HeldCell, error) {
	cells := cellSet(cellsOf(points))
	m := &models{sw: sw, cells: cells, cache: map[time.Duration]*model{}}
	md, err := m.at(f.EtaRTT)
	if err != nil {
		return nil, err
	}
	fsw := f.Swarm(sw)
	all := cells.sample(nil)
	preds := make([][]float64, len(cells))
	obs := make([][]float64, len(cells))
	r := rand.New(rand.NewPCG(seed, 0x401d))
	for _, k := range f.refits {
		bm, err := m.at(k.eta)
		if err != nil {
			return nil, err
		}
		bsw := k.swarm(sw)
		s := cells.sample(r)
		for i := range cells {
			preds[i] = append(preds[i], bm.predict(i, &bsw))
			obs[i] = append(obs[i], s.obs[i])
		}
	}
	hs := make([]HeldCell, len(cells))
	for i, c := range cells {
		var mins float64
		for _, p := range c.runs {
			mins += p.Minutes
		}
		p := md.predict(i, &fsw)
		hs[i] = HeldCell{
			CellFit: CellFit{
				Cell: c.cell, Runs: len(c.runs), Minutes: mins, Observed: all.obs[i],
				Predicted: p, Slack: md.slack[i], Got: md.got[i], Short: fsw.short(md.got[i]),
			},
			ObservedCI: [2]float64{all.obs[i], all.obs[i]}, Band: [2]float64{p, p},
		}
		if len(f.refits) > 1 {
			hs[i].ObservedCI, hs[i].Band = interval(obs[i]), interval(preds[i])
		}
	}
	return hs, nil
}

// rowKnees fits each relay placement's bad share over its relay's capacity
// to a logistic of its own: the runs' (all, and resampled) and the fit's
// (pred).
func rowKnees(cells cellSet, all, pred sample, samples []sample) []RowKnee {
	type row struct {
		cell Cell
		idx  []int
	}
	var rows []*row
	byRow := map[Cell]*row{}
	for i, c := range cells {
		k := c.cell
		k.RelayMbps = 0
		r, ok := byRow[k]
		if !ok {
			r = &row{cell: k}
			byRow[k] = r
			rows = append(rows, r)
		}
		r.idx = append(r.idx, i)
	}
	knee := func(r *row, s sample) float64 {
		mbps, obs, w := make([]float64, len(r.idx)), make([]float64, len(r.idx)), make([]float64, len(r.idx))
		for j, i := range r.idx {
			mbps[j], obs[j], w[j] = cells[i].cell.RelayMbps, s.obs[i], s.w[i]
		}
		return logisticKnee(mbps, obs, w)
	}
	var out []RowKnee
	for _, r := range rows {
		rel, aud := cityOrZero(r.cell.Relay), cityOrZero(r.cell.Audience)
		rk := RowKnee{Cell: r.cell, RTT: geo.At(rel).RTT(geo.At(aud)), KneeMbps: knee(r, all), FitMbps: knee(r, pred), Eta: math.NaN(), EtaFit: math.NaN()}
		if len(samples) > 1 {
			ks := make([]float64, len(samples))
			parallel(len(samples), func(b int) { ks[b] = knee(r, samples[b]) })
			rk.KneeCI = interval(ks)
		}
		out = append(out, rk)
	}
	// Each group of placements against its nearest.
	for i := range out {
		ref := -1
		for j := range out {
			g, h := out[i].Cell, out[j].Cell
			g.Relay, h.Relay = "", ""
			if g == h && (ref < 0 || out[j].RTT < out[ref].RTT) {
				ref = j
			}
		}
		if ref < 0 {
			continue
		}
		out[i].Eta = out[ref].KneeMbps / out[i].KneeMbps
		out[i].EtaFit = out[ref].FitMbps / out[i].FitMbps
	}
	return out
}

// logisticKnee fits obs over x to 1/(1+exp((x-k)/w)), weighted, and gives
// k; NaN where obs never crosses a half.
func logisticKnee(x, obs, w []float64) float64 {
	lo, hi := false, false
	for _, o := range obs {
		lo, hi = lo || o < 0.5, hi || o > 0.5
	}
	if !lo || !hi {
		return math.NaN()
	}
	k0 := 0.0
	for i := range x {
		if obs[i] > 0.5 {
			k0 = max(k0, x[i])
		}
	}
	scale := 0.0
	for _, v := range x {
		scale = max(scale, v)
	}
	y := nelderMead(func(y []float64) float64 {
		k, s := y[0], math.Exp(y[1])
		var e float64
		for i := range x {
			d := obs[i] - 1/(1+math.Exp((x[i]-k)/s))
			e += w[i] * d * d
		}
		return e
	}, []float64{k0, math.Log(scale / 20)})
	return y[0]
}

// interval is the 2.5th and 97.5th percentiles of vs, by nearest rank,
// NaNs aside.
func interval(vs []float64) [2]float64 {
	vs = slices.DeleteFunc(slices.Clone(vs), math.IsNaN)
	if len(vs) == 0 {
		return [2]float64{math.NaN(), math.NaN()}
	}
	slices.Sort(vs)
	at := func(q float64) float64 {
		i := int(math.Ceil(q*float64(len(vs)))) - 1
		return vs[min(max(i, 0), len(vs)-1)]
	}
	return [2]float64{at(0.025), at(0.975)}
}

func parallel(n int, do func(int)) {
	var wg sync.WaitGroup
	next := make(chan int)
	for range min(n, runtime.GOMAXPROCS(0)) {
		wg.Go(func() {
			for i := range next {
				do(i)
			}
		})
	}
	for i := range n {
		next <- i
	}
	close(next)
	wg.Wait()
}

// nelderMead minimizes f from x0 by the downhill simplex.
func nelderMead(f func([]float64) float64, x0 []float64) []float64 {
	n := len(x0)
	pts := make([][]float64, n+1)
	vals := make([]float64, n+1)
	for i := range pts {
		pts[i] = slices.Clone(x0)
		if i > 0 {
			step := 0.1 * math.Abs(x0[i-1])
			if step < 1e-3 {
				step = 0.1
			}
			pts[i][i-1] += step
		}
		vals[i] = f(pts[i])
	}
	at := func(a []float64, t float64, b []float64) []float64 {
		out := make([]float64, n)
		for i := range out {
			out[i] = a[i] + t*(b[i]-a[i])
		}
		return out
	}
	for range 2000 {
		order := make([]int, n+1)
		for i := range order {
			order[i] = i
		}
		slices.SortStableFunc(order, func(a, b int) int { return cmp.Compare(vals[a], vals[b]) })
		sp, sv := make([][]float64, n+1), make([]float64, n+1)
		for i, j := range order {
			sp[i], sv[i] = pts[j], vals[j]
		}
		pts, vals = sp, sv
		if vals[n]-vals[0] <= 1e-14*(1+math.Abs(vals[0])) {
			break
		}
		c := make([]float64, n)
		for _, p := range pts[:n] {
			for i := range c {
				c[i] += p[i] / float64(n)
			}
		}
		r := at(c, -1, pts[n])
		fr := f(r)
		switch {
		case fr < vals[0]:
			e := at(c, -2, pts[n])
			if fe := f(e); fe < fr {
				pts[n], vals[n] = e, fe
			} else {
				pts[n], vals[n] = r, fr
			}
		case fr < vals[n-1]:
			pts[n], vals[n] = r, fr
		default:
			k := at(c, 0.5, pts[n])
			if fr < vals[n] {
				k = at(c, -0.5, pts[n])
			}
			if fk := f(k); fk < min(fr, vals[n]) {
				pts[n], vals[n] = k, fk
				continue
			}
			for i := 1; i <= n; i++ {
				pts[i] = at(pts[0], 0.5, pts[i])
				vals[i] = f(pts[i])
			}
		}
	}
	best := 0
	for i := range vals {
		if vals[i] < vals[best] {
			best = i
		}
	}
	return pts[best]
}
