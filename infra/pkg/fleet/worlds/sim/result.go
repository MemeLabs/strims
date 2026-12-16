// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"bufio"
	"cmp"
	"encoding/csv"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/klauspost/compress/zstd"
)

// Bad are bad viewer-minutes by cause.
type Bad struct {
	// Shortfall is minutes short of the stream.
	Shortfall float64
	// Stall is minutes stalled on thin supply.
	Stall float64
	// Startup is minutes joining before playing.
	Startup float64
	// Outage is minutes of streams whose push had no relay.
	Outage float64
	// Churn is minutes relinking after a supplying relay left.
	Churn float64
	// Stranded is minutes of viewers no relay bootstrapped.
	Stranded float64
}

func (b *Bad) add(o Bad) {
	b.Shortfall += o.Shortfall
	b.Stall += o.Stall
	b.Startup += o.Startup
	b.Outage += o.Outage
	b.Churn += o.Churn
	b.Stranded += o.Stranded
}

func (b Bad) scaled(x float64) Bad {
	return Bad{b.Shortfall * x, b.Stall * x, b.Startup * x, b.Outage * x, b.Churn * x, b.Stranded * x}
}

// Total is every cause's minutes.
func (b Bad) Total() float64 {
	return b.Shortfall + b.Stall + b.Startup + b.Outage + b.Churn + b.Stranded
}

// Result is a run's scorecard.
type Result struct {
	Scenario   string
	Controller string
	Seed       uint64
	Oracle     bool
	// Cost is what the nodes cost through the run's end, in the snapshot's
	// base currency.
	Cost          cloud.Charges
	ViewerMinutes float64
	Bad           Bad
	BadMinutes    float64
	// Score is cost plus the price of the bad minutes.
	Score        float64
	StartupP50   float64
	StartupP95   float64
	LagP50       float64
	LagP95       float64
	IngressDrops int
	Creates      int
	CreateErrors int
	Deletes      int
	Failures     int
	Assigns      int
	Unassigns    int
	PeakRelays   int
	RelayHours   float64
	// Utilization is serving relays' mean egress over capacity.
	Utilization float64
	// FailedSteps are the controller's steps that failed; StepError is the
	// first one's error.
	FailedSteps int
	StepError   string `json:",omitempty"`
	// Restarts are the controller's restarts.
	Restarts int
	// MaxStray is the longest a DNS record outlived its node.
	MaxStray time.Duration
	// StepWall is the controller's wall time.
	StepWall time.Duration `json:"-"`
	// row is the run's row, as fields.go declares it.
	row runRow
}

type metrics struct {
	viewerMinutes float64
	bad           Bad
	startup, lag  hist
	ingressDrops  int
	counts        map[string]int
	errors        map[string]int
	relayHours    float64
	utilHours     float64
	peak          int
	stepWall      time.Duration
	stepErr       error
	failedSteps   int
	maxStray      time.Duration
}

// hist is weighted values.
type hist struct {
	v, w []float64
}

func (h *hist) add(v, w float64) {
	if w > 0 {
		h.v = append(h.v, v)
		h.w = append(h.w, w)
	}
}

func (h *hist) quantile(q float64) float64 {
	if len(h.v) == 0 {
		return 0
	}
	idx := make([]int, len(h.v))
	var total float64
	for i := range idx {
		idx[i] = i
		total += h.w[i]
	}
	slices.SortStableFunc(idx, func(a, b int) int { return cmp.Compare(h.v[a], h.v[b]) })
	var acc float64
	for _, i := range idx {
		if acc += h.w[i]; acc >= q*total {
			return h.v[i]
		}
	}
	return h.v[idx[len(idx)-1]]
}

// action is a change to the fleet.
type action struct {
	kind  string
	relay fleet.RelayID
	swarm fleet.SwarmID
	// detail is the kind's argument, a plan at a location for a create.
	detail string
	err    error
	// fault is the scenario's fault the call drew: fail, lost or
	// ambiguous.
	fault string
}

func (s *Sim) record(a action) {
	if s.m.counts == nil {
		s.m.counts, s.m.errors = map[string]int{}, map[string]int{}
	}
	if a.err == nil && a.fault != "lost" || a.fault == "ambiguous" {
		s.m.counts[a.kind]++
	} else {
		s.m.errors[a.kind]++
	}
	if s.out != nil {
		e := ""
		if a.err != nil {
			e = a.err.Error()
		}
		s.out.actions.write(fleetActionsRow{
			Seq: s.out.seq, Tick: int64(s.k), TS: s.since(), Kind: a.kind, Account: a.relay.Account, Node: a.relay.Node,
			Swarm: string(a.swarm), Detail: a.detail, Error: e, Fault: a.fault,
		})
		s.out.seq++
	}
}

func (s *Sim) since() float64 { return s.now.Sub(s.start).Seconds() }

// at is t's seconds from the run's start; nil for the zero time.
func (s *Sim) at(t time.Time) *float64 {
	if t.IsZero() {
		return nil
	}
	x := t.Sub(s.start).Seconds()
	return &x
}

// tables are a run's tables, as fields.go declares them.
type tables struct {
	dir     string
	ticks   *table[fleetTicksRow]
	swarms  *table[fleetSwarmTicksRow]
	actions *table[fleetActionsRow]
	hours   *table[fleetRelayHoursRow]
	// seq numbers the actions.
	seq int64
	// hour is the run's hour sums are of: each live node's egress and
	// routed seconds.
	hour int
	sums map[*node]*relayHour
}

// relayHour is a node's egress bytes and routed seconds in an hour.
type relayHour struct{ egress, routed float64 }

func newTables(dir string) (*tables, error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	t := &tables{dir: dir, sums: map[*node]*relayHour{}}
	var err error
	if t.ticks, err = openTable[fleetTicksRow](dir); err != nil {
		return nil, err
	}
	if t.swarms, err = openTable[fleetSwarmTicksRow](dir); err != nil {
		return nil, err
	}
	if t.actions, err = openTable[fleetActionsRow](dir); err != nil {
		return nil, err
	}
	t.hours, err = openTable[fleetRelayHoursRow](dir)
	return t, err
}

// writeHours writes the nodes' sums of the hour, by account and node.
func (t *tables) writeHours() {
	ns := slices.SortedFunc(maps.Keys(t.sums), func(x, y *node) int {
		return cmp.Or(cmp.Compare(x.a.snap.Name, y.a.snap.Name), cmp.Compare(x.n.ID, y.n.ID))
	})
	for _, n := range ns {
		x := t.sums[n]
		t.hours.write(fleetRelayHoursRow{Account: n.a.snap.Name, Node: n.n.ID, Hour: int64(t.hour), EgressBytes: x.egress, RoutedS: x.routed})
	}
	clear(t.sums)
}

// column is a table column's name and DuckDB type.
type column struct{ name, typ string }

// tableSpec is a table's name, its columns and whether it is written
// zstd-compressed.
type tableSpec struct {
	name    string
	zstd    bool
	columns []column
}

// tableRow is a row of a table fields.go declares.
type tableRow interface {
	spec() *tableSpec
	values() []any
}

// table is a CSV table, `<name>.csv` or `<name>.csv.zst`, with its
// `<name>.schema.json` of its columns.
type table[R tableRow] struct {
	spec *tableSpec
	f    *os.File
	z    *zstd.Encoder
	b    *bufio.Writer
	w    *csv.Writer
	rec  []string
}

func openTable[R tableRow](dir string) (*table[R], error) {
	var r R
	sp := r.spec()
	name := sp.name + ".csv"
	if sp.zstd {
		name += ".zst"
	}
	f, err := os.Create(filepath.Join(dir, name))
	if err != nil {
		return nil, err
	}
	t := &table[R]{spec: sp, f: f}
	var out io.Writer = f
	if sp.zstd {
		if t.z, err = zstd.NewWriter(f, zstd.WithEncoderConcurrency(1)); err != nil {
			f.Close()
			return nil, err
		}
		out = t.z
	}
	t.b = bufio.NewWriterSize(out, 1<<16)
	t.w = csv.NewWriter(t.b)
	t.rec = make([]string, len(sp.columns))
	for i, c := range sp.columns {
		t.rec[i] = c.name
	}
	return t, t.w.Write(t.rec)
}

func (t *table[R]) write(r R) {
	for i, v := range r.values() {
		t.rec[i] = csvValue(v)
	}
	// A write error sticks in the writer, and close returns it.
	_ = t.w.Write(t.rec)
}

// csvValue is v as a CSV field: none (a nil pointer) empty.
func csvValue(v any) string {
	switch x := v.(type) {
	case int64:
		return strconv.FormatInt(x, 10)
	case float64:
		return strconv.FormatFloat(x, 'g', -1, 64)
	case string:
		return x
	case bool:
		return strconv.FormatBool(x)
	case *int64:
		if x != nil {
			return strconv.FormatInt(*x, 10)
		}
	case *float64:
		if x != nil {
			return strconv.FormatFloat(*x, 'g', -1, 64)
		}
	case *bool:
		if x != nil {
			return strconv.FormatBool(*x)
		}
	default:
		panic(fmt.Sprintf("sim: a column of %T", v))
	}
	return ""
}

func (t *table[R]) close() error {
	t.w.Flush()
	err := t.w.Error()
	if e := t.b.Flush(); err == nil {
		err = e
	}
	if t.z != nil {
		if e := t.z.Close(); err == nil {
			err = e
		}
	}
	if e := t.f.Close(); err == nil {
		err = e
	}
	if err != nil {
		return err
	}
	type col struct {
		Name string `json:"name"`
		Type string `json:"type"`
	}
	cs := make([]col, len(t.spec.columns))
	for i, c := range t.spec.columns {
		cs[i] = col{c.name, c.typ}
	}
	b, _ := json.Marshal(map[string][]col{"columns": cs})
	return os.WriteFile(filepath.Join(filepath.Dir(t.f.Name()), t.spec.name+".schema.json"), append(b, '\n'), 0o644)
}

// cost is what the accounts' nodes cost through now, in the base currency.
func (s *Sim) cost() (cloud.Charges, error) {
	out := cloud.Charges{Currency: s.snap.FX.Base}
	for _, a := range s.accounts {
		c := a.bill.Accrued(s.now)
		if c.Currency == "" {
			continue
		}
		for _, p := range []struct {
			from float64
			to   *float64
		}{{c.Compute, &out.Compute}, {c.Setup, &out.Setup}, {c.IPv4, &out.IPv4}, {c.Traffic, &out.Traffic}} {
			v, err := s.base(p.from, c.Currency)
			if err != nil {
				return out, err
			}
			*p.to += v
		}
	}
	return out, nil
}

// base is x in currency cur, in the snapshot's base currency.
func (s *Sim) base(x float64, cur string) (float64, error) {
	m, err := s.snap.FX.Convert(cloud.Money{Amount: x, Currency: cur})
	return m.Amount, err
}

func (s *Sim) writeTick() error {
	var live, serving, routed, stray int
	var egress, capacity float64
	for _, a := range s.accounts {
		for _, n := range a.live() {
			live++
			if n.serving() {
				serving++
				capacity += n.capMbps
			}
			egress += n.egressMbps
		}
	}
	for _, n := range s.records {
		if n.gone() {
			stray++
			s.m.maxStray = max(s.m.maxStray, s.now.Sub(n.goneAt))
		} else {
			routed++
		}
	}
	s.m.peak = max(s.m.peak, serving)
	if s.out == nil {
		return nil
	}
	var viewers int
	var demandMbps float64
	streams := s.liveStreams()
	for _, st := range streams {
		for _, v := range st.viewers {
			viewers += v
			demandMbps += float64(v) * st.d.BitrateMbps
		}
	}
	if h := int(s.now.Sub(s.start) / time.Hour); h != s.out.hour {
		s.out.writeHours()
		s.out.hour = h
	}
	secs := s.tick.Seconds()
	for _, a := range s.accounts {
		for _, n := range a.live() {
			x := s.out.sums[n]
			if x == nil {
				x = &relayHour{}
				s.out.sums[n] = x
			}
			// As serve bills it.
			x.egress += float64(uint64(n.egressMbps * 1e6 / 8 * secs))
			if s.records[n.id()] != nil {
				x.routed += secs
			}
		}
	}
	c, err := s.cost()
	if err != nil {
		return err
	}
	s.out.ticks.write(fleetTicksRow{
		Tick: int64(s.k), TS: s.since(), Viewers: int64(viewers), Streams: int64(len(streams)), RelaysLive: int64(live),
		RelaysServing: int64(serving), RelaysRouted: int64(routed), RelaysStray: int64(stray), EgressMbps: egress, CapacityMbps: capacity,
		DemandMbps: demandMbps, Charged: c.Total().Amount,
	})
	return nil
}

func (s *Sim) writeSwarm(f *flow, b Bad) {
	if s.out == nil {
		return
	}
	ingress := ""
	if f.st.ingress != nil {
		ingress = f.st.ingress.n.ID
	}
	s.out.swarms.write(fleetSwarmTicksRow{
		Tick: int64(s.k), Swarm: string(f.st.id), Viewers: int64(f.nAll), Stranded: int64(f.stranded),
		Relays: int64(len(f.relays)), Ingress: ingress, Delivered: f.st.delivered,
		ShortfallMinutes: b.Shortfall, StallMinutes: b.Stall, StartupMinutes: b.Startup, OutageMinutes: b.Outage,
		ChurnMinutes: b.Churn, StrandedMinutes: b.Stranded,
	})
}

func (s *Sim) finish() (*Result, error) {
	c, err := s.cost()
	if err != nil {
		return nil, err
	}
	r := &Result{
		Scenario: s.sc.Name, Controller: s.ctrl.Name(), Seed: s.seed, Oracle: s.opts.Oracle, Cost: c,
		ViewerMinutes: s.m.viewerMinutes, Bad: s.m.bad, BadMinutes: s.m.bad.Total(),
		StartupP50: s.m.startup.quantile(0.5), StartupP95: s.m.startup.quantile(0.95),
		LagP50: s.m.lag.quantile(0.5), LagP95: s.m.lag.quantile(0.95),
		IngressDrops: s.m.ingressDrops, Creates: s.m.counts["create"], CreateErrors: s.m.errors["create"],
		Deletes: s.m.counts["delete"], Failures: s.m.counts["fail"], Assigns: s.m.counts["assign"], Unassigns: s.m.counts["unassign"],
		PeakRelays: s.m.peak, RelayHours: s.m.relayHours, StepWall: s.m.stepWall, FailedSteps: s.m.failedSteps + s.loop.FailedSteps,
		Restarts: s.m.counts["restart"], MaxStray: s.m.maxStray,
	}
	if s.m.stepErr != nil {
		r.StepError = s.m.stepErr.Error()
	}
	r.Score = c.Total().Amount + s.sc.Price*r.BadMinutes
	if s.m.relayHours > 0 {
		r.Utilization = s.m.utilHours / s.m.relayHours
	}
	r.row = runRow{
		Currency: c.Currency, ComputeCost: c.Compute, SetupCost: c.Setup, Ipv4Cost: c.IPv4, TrafficCost: c.Traffic,
		Price: s.sc.Price, Score: r.Score, ViewerMinutes: r.ViewerMinutes,
		ShortfallMinutes: r.Bad.Shortfall, StallMinutes: r.Bad.Stall, StartupMinutes: r.Bad.Startup,
		OutageMinutes: r.Bad.Outage, ChurnMinutes: r.Bad.Churn, StrandedMinutes: r.Bad.Stranded,
		StartupP50S: r.StartupP50, StartupP95S: r.StartupP95, LagP50S: r.LagP50, LagP95S: r.LagP95,
		IngressDrops: int64(r.IngressDrops), Creates: int64(r.Creates), CreateErrors: int64(r.CreateErrors),
		Deletes: int64(r.Deletes), Failures: int64(r.Failures), Assigns: int64(r.Assigns), Unassigns: int64(r.Unassigns),
		PeakRelays: int64(r.PeakRelays), RelayHours: r.RelayHours, Utilization: r.Utilization, FailedSteps: int64(r.FailedSteps),
		Restarts: int64(r.Restarts),
	}
	if s.out == nil {
		return r, nil
	}
	relays, err := openTable[fleetRelaysRow](s.out.dir)
	if err != nil {
		return nil, err
	}
	bills, err := openTable[fleetBillsRow](s.out.dir)
	if err != nil {
		return nil, err
	}
	for _, a := range s.accounts {
		for _, n := range a.liveAndGone() {
			nc, _ := a.bill.NodeAccrued(n.n.ID, s.now)
			cost, err := s.base(nc.Total().Amount, nc.Currency)
			if nc.Currency == "" {
				cost, err = 0, nil
			}
			if err != nil {
				return nil, err
			}
			relays.write(fleetRelaysRow{
				Account: a.snap.Name, Node: n.n.ID, Name: n.n.Name, Location: n.n.Location, Hub: n.place.Hub.Name(), Plan: n.plan.ID,
				Term: n.n.Term, CapacityMbps: n.capMbps, CreatedS: n.n.CreatedAt.Sub(s.start).Seconds(),
				ServingS: n.servingAt.Sub(s.start).Seconds(), FailedS: s.at(n.failedAt), DeletedS: s.at(n.deletedAt),
				State: string(n.n.State), Cost: cost,
			})
		}
		ch := a.bill.Charges(s.now)
		bills.write(fleetBillsRow{Account: a.snap.Name, Currency: ch.Currency, Compute: ch.Compute, Setup: ch.Setup,
			Ipv4: ch.IPv4, Traffic: ch.Traffic})
	}
	s.out.writeHours()
	for _, close := range []func() error{s.out.ticks.close, s.out.swarms.close, s.out.actions.close, s.out.hours.close, relays.close, bills.close} {
		if err := close(); err != nil {
			return nil, err
		}
	}
	return r, nil
}

// liveAndGone are every node the account made, by ID.
func (a *account) liveAndGone() []*node {
	var ns []*node
	for _, n := range a.nodes {
		ns = append(ns, n)
	}
	slices.SortFunc(ns, func(x, y *node) int { return cmp.Compare(x.n.ID, y.n.ID) })
	return ns
}

// Job is a run's identity, as the sim lab's store keeps a job
// (hack/simlab/store_host.py's fold): its key, what ran and where.
type Job struct {
	// K is the run's key: a hash of everything that decides its result.
	K    string `json:"k"`
	Sim  string `json:"sim"`
	Test string `json:"test"`
	Cell string `json:"cell"`
	Arm  string `json:"arm"`
	Seed uint64 `json:"seed"`
	// Env is the run's settings, FLEETSIM_ names.
	Env          map[string]string `json:"env"`
	Commit       string            `json:"commit,omitempty"`
	Dirty        *bool             `json:"dirty,omitempty"`
	BinarySHA256 string            `json:"binary_sha256,omitempty"`
	WallS        float64           `json:"wall_s"`
	At           string            `json:"at"`
	Row          runRow            `json:"row"`
}

// WriteJob writes j, its row r's, as job.json in dir, beside the run's
// tables.
func WriteJob(dir string, j Job, r *Result) error {
	j.Row = r.row
	b, err := json.MarshalIndent(j, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(dir, "job.json"), append(b, '\n'), 0o644)
}
