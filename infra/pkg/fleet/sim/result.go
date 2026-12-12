// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"bufio"
	"cmp"
	"encoding/csv"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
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
	// Cost is the vendors' charges in the snapshot's base currency.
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
	// Unmeasured are the plans run without a measured capacity.
	Unmeasured []string
	// StepWall is the controller's wall time.
	StepWall time.Duration `json:"-"`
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
}

func (s *Sim) record(a action) {
	if s.m.counts == nil {
		s.m.counts, s.m.errors = map[string]int{}, map[string]int{}
	}
	if a.err != nil {
		s.m.errors[a.kind]++
	} else {
		s.m.counts[a.kind]++
	}
	if s.out != nil {
		e := ""
		if a.err != nil {
			e = a.err.Error()
		}
		s.out.actions.row(s.k, s.since(), a.kind, a.relay.Account, a.relay.Node, string(a.swarm), a.detail, e)
	}
}

func (s *Sim) since() float64 { return s.now.Sub(s.start).Seconds() }

// tables are a run's CSV tables and their schemas.
type tables struct {
	dir                    string
	ticks, swarms, actions *table
	lastBad                float64
}

type table struct {
	name string
	cols [][2]string
	f    *os.File
	w    *bufio.Writer
}

func newTables(dir string) (*tables, error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	t := &tables{dir: dir}
	var err error
	open := func(name string, cols ...string) *table {
		if err != nil {
			return nil
		}
		var tb *table
		tb, err = newTable(dir, name, cols...)
		return tb
	}
	t.ticks = open("ticks", "tick BIGINT", "t_s DOUBLE", "viewers BIGINT", "streams BIGINT", "relays_live BIGINT",
		"relays_serving BIGINT", "relays_routed BIGINT", "egress_mbps DOUBLE", "capacity_mbps DOUBLE", "demand_mbps DOUBLE",
		"bad_minutes DOUBLE", "cost DOUBLE")
	t.swarms = open("swarm_ticks", "tick BIGINT", "swarm VARCHAR", "viewers BIGINT", "stranded BIGINT", "relays BIGINT",
		"ingress VARCHAR", "delivered DOUBLE", "bad_minutes DOUBLE")
	t.actions = open("actions", "tick BIGINT", "t_s DOUBLE", "kind VARCHAR", "account VARCHAR", "node VARCHAR", "swarm VARCHAR",
		"detail VARCHAR", "error VARCHAR")
	return t, err
}

// newTable opens name.csv with cols given as "name TYPE".
func newTable(dir, name string, cols ...string) (*table, error) {
	f, err := os.Create(filepath.Join(dir, name+".csv"))
	if err != nil {
		return nil, err
	}
	t := &table{name: name, f: f, w: bufio.NewWriter(f)}
	var names []string
	for _, c := range cols {
		n, typ, _ := strings.Cut(c, " ")
		t.cols = append(t.cols, [2]string{n, typ})
		names = append(names, n)
	}
	fmt.Fprintln(t.w, strings.Join(names, ","))
	return t, nil
}

func (t *table) row(vals ...any) {
	for i, v := range vals {
		if i > 0 {
			t.w.WriteByte(',')
		}
		switch x := v.(type) {
		case float64:
			t.w.WriteString(strconv.FormatFloat(x, 'g', 9, 64))
		case string:
			t.w.WriteString(strings.Map(func(r rune) rune {
				if r == ',' || r == '"' || r == '\n' || r == '\r' {
					return ' '
				}
				return r
			}, x))
		default:
			fmt.Fprint(t.w, x)
		}
	}
	t.w.WriteByte('\n')
}

func (t *table) close() error {
	if err := t.w.Flush(); err != nil {
		return err
	}
	if err := t.f.Close(); err != nil {
		return err
	}
	type col struct {
		Name string `json:"name"`
		Type string `json:"type"`
	}
	var cs []col
	for _, c := range t.cols {
		cs = append(cs, col{c[0], c[1]})
	}
	b, _ := json.Marshal(map[string][]col{"columns": cs})
	return os.WriteFile(filepath.Join(filepath.Dir(t.f.Name()), t.name+".schema.json"), append(b, '\n'), 0o644)
}

// cost is the accounts' charges at now in the base currency.
func (s *Sim) cost() (cloud.Charges, error) {
	out := cloud.Charges{Currency: s.snap.FX.Base}
	for _, a := range s.accounts {
		c := a.bill.Charges(s.now)
		if c.Currency == "" {
			continue
		}
		conv := func(x float64) (float64, error) {
			m, err := s.snap.FX.Convert(cloud.Money{Amount: x, Currency: c.Currency})
			return m.Amount, err
		}
		for _, p := range []struct {
			from float64
			to   *float64
		}{{c.Compute, &out.Compute}, {c.Setup, &out.Setup}, {c.IPv4, &out.IPv4}, {c.Traffic, &out.Traffic}} {
			v, err := conv(p.from)
			if err != nil {
				return out, err
			}
			*p.to += v
		}
	}
	return out, nil
}

func (s *Sim) writeTick() error {
	var live, serving, routed int
	var egress, capacity float64
	for _, a := range s.accounts {
		for _, n := range a.live() {
			live++
			if n.serving() {
				serving++
				capacity += n.capMbps
			}
			if n.routed {
				routed++
			}
			egress += n.egressMbps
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
	c, err := s.cost()
	if err != nil {
		return err
	}
	bad := s.m.bad.Total()
	s.out.ticks.row(s.k, s.since(), viewers, len(streams), live, serving, routed, egress, capacity, demandMbps, bad-s.out.lastBad, c.Total().Amount)
	s.out.lastBad = bad
	return nil
}

func (s *Sim) writeSwarm(f *flow, bad float64) {
	if s.out == nil {
		return
	}
	ingress := ""
	if f.st.ingress != nil {
		ingress = f.st.ingress.n.ID
	}
	s.out.swarms.row(s.k, string(f.st.id), int(f.nAll), int(f.stranded), len(f.relays), ingress, f.st.delivered, bad)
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
		PeakRelays: s.m.peak, RelayHours: s.m.relayHours, StepWall: s.m.stepWall,
	}
	r.Score = c.Total().Amount + s.sc.Price*r.BadMinutes
	if s.m.relayHours > 0 {
		r.Utilization = s.m.utilHours / s.m.relayHours
	}
	unmeasured := map[string]bool{}
	for _, a := range s.accounts {
		for _, n := range a.nodes {
			if !n.measured {
				unmeasured[a.snap.Name+"/"+n.plan.ID] = true
			}
		}
	}
	for p := range unmeasured {
		r.Unmeasured = append(r.Unmeasured, p)
	}
	slices.Sort(r.Unmeasured)
	if s.out == nil {
		return r, nil
	}
	relays, err := newTable(s.out.dir, "relays", "account VARCHAR", "node VARCHAR", "location VARCHAR", "hub VARCHAR",
		"plan VARCHAR", "term VARCHAR", "capacity_mbps DOUBLE", "measured BOOLEAN", "created_s DOUBLE", "serving_s DOUBLE",
		"state VARCHAR", "cost DOUBLE")
	if err != nil {
		return nil, err
	}
	bill, err := newTable(s.out.dir, "bill", "account VARCHAR", "currency VARCHAR", "compute DOUBLE", "setup DOUBLE",
		"ipv4 DOUBLE", "traffic DOUBLE")
	if err != nil {
		return nil, err
	}
	for _, a := range s.accounts {
		for _, n := range a.liveAndGone() {
			nc, _ := a.bill.NodeCharges(n.n.ID, s.now)
			relays.row(a.snap.Name, n.n.ID, n.n.Location, n.place.Hub.Name(), n.plan.ID, n.n.Term, n.capMbps, n.measured,
				n.n.CreatedAt.Sub(s.start).Seconds(), n.servingAt.Sub(s.start).Seconds(), string(n.n.State), nc.Total().Amount)
		}
		ch := a.bill.Charges(s.now)
		bill.row(a.snap.Name, ch.Currency, ch.Compute, ch.Setup, ch.IPv4, ch.Traffic)
	}
	for _, t := range []*table{s.out.ticks, s.out.swarms, s.out.actions, relays, bill} {
		if err := t.close(); err != nil {
			return nil, err
		}
	}
	b, err := json.MarshalIndent(r, "", "  ")
	if err != nil {
		return nil, err
	}
	return r, os.WriteFile(filepath.Join(s.out.dir, "result.json"), append(b, '\n'), 0o644)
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

// WriteResults writes runs' results as one table, results.csv, in dir.
func WriteResults(dir string, rs []*Result) error {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	t, err := newTable(dir, "results", "scenario VARCHAR", "controller VARCHAR", "oracle BOOLEAN", "seed BIGINT", "score DOUBLE",
		"cost DOUBLE", "compute DOUBLE", "setup DOUBLE", "ipv4 DOUBLE", "traffic DOUBLE", "viewer_minutes DOUBLE", "bad_minutes DOUBLE",
		"shortfall DOUBLE", "stall DOUBLE", "startup DOUBLE", "outage DOUBLE", "churn DOUBLE", "stranded DOUBLE",
		"startup_p50 DOUBLE", "startup_p95 DOUBLE", "lag_p50 DOUBLE", "lag_p95 DOUBLE", "ingress_drops BIGINT", "creates BIGINT",
		"create_errors BIGINT", "deletes BIGINT", "failures BIGINT", "assigns BIGINT", "unassigns BIGINT", "peak_relays BIGINT",
		"relay_hours DOUBLE", "utilization DOUBLE")
	if err != nil {
		return err
	}
	for _, r := range rs {
		c, b := r.Cost, r.Bad
		t.row(r.Scenario, r.Controller, r.Oracle, r.Seed, r.Score, c.Total().Amount, c.Compute, c.Setup, c.IPv4, c.Traffic,
			r.ViewerMinutes, r.BadMinutes, b.Shortfall, b.Stall, b.Startup, b.Outage, b.Churn, b.Stranded,
			r.StartupP50, r.StartupP95, r.LagP50, r.LagP95, r.IngressDrops, r.Creates, r.CreateErrors, r.Deletes, r.Failures,
			r.Assigns, r.Unassigns, r.PeakRelays, r.RelayHours, r.Utilization)
	}
	return t.close()
}

// ReadResults reads the results table WriteResults wrote in dir.
func ReadResults(dir string) ([]*Result, error) {
	f, err := os.Open(filepath.Join(dir, "results.csv"))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	rows, err := csv.NewReader(f).ReadAll()
	if err != nil || len(rows) == 0 {
		return nil, err
	}
	col := map[string]int{}
	for i, n := range rows[0] {
		col[n] = i
	}
	var out []*Result
	for _, row := range rows[1:] {
		fl := func(n string) float64 { x, _ := strconv.ParseFloat(row[col[n]], 64); return x }
		in := func(n string) int { return int(fl(n)) }
		seed, _ := strconv.ParseUint(row[col["seed"]], 10, 64)
		out = append(out, &Result{
			Scenario: row[col["scenario"]], Controller: row[col["controller"]], Oracle: row[col["oracle"]] == "true", Seed: seed,
			Score: fl("score"), ViewerMinutes: fl("viewer_minutes"), BadMinutes: fl("bad_minutes"),
			Cost: cloud.Charges{Compute: fl("compute"), Setup: fl("setup"), IPv4: fl("ipv4"), Traffic: fl("traffic")},
			Bad: Bad{Shortfall: fl("shortfall"), Stall: fl("stall"), Startup: fl("startup"), Outage: fl("outage"), Churn: fl("churn"),
				Stranded: fl("stranded")},
			StartupP50: fl("startup_p50"), StartupP95: fl("startup_p95"), LagP50: fl("lag_p50"), LagP95: fl("lag_p95"),
			IngressDrops: in("ingress_drops"), Creates: in("creates"), CreateErrors: in("create_errors"), Deletes: in("deletes"),
			Failures: in("failures"), Assigns: in("assigns"), Unassigns: in("unassigns"), PeakRelays: in("peak_relays"),
			RelayHours: fl("relay_hours"), Utilization: fl("utilization"),
		})
	}
	return out, nil
}
