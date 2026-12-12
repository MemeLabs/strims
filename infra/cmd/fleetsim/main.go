// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Command fleetsim runs fleet controllers in the fleet simulator.
package main

import (
	"context"
	"fmt"
	"math"
	"math/rand/v2"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"text/tabwriter"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
	"github.com/spf13/cobra"
)

func main() {
	root := &cobra.Command{
		Use:           "fleetsim",
		Short:         "Run fleet controllers in the fleet simulator",
		SilenceUsage:  true,
		SilenceErrors: true,
	}
	root.AddCommand(runCmd(), compareCmd(), traceCmd(), listCmd(), fitCmd())
	if err := root.Execute(); err != nil {
		fmt.Fprintln(os.Stderr, "fleetsim:", err)
		os.Exit(1)
	}
}

type runFlags struct {
	scenario string
	seeds    string
	days     float64
	oracle   bool
	out      string
	jobs     int
	trace    string
	set      []string
}

func (f *runFlags) add(c *cobra.Command) {
	c.Flags().StringVarP(&f.scenario, "scenario", "s", "week", "scenario name or YAML file")
	c.Flags().StringVar(&f.seeds, "seeds", "1", "seeds: N, A..B or a comma list")
	c.Flags().Float64Var(&f.days, "days", 0, "cut the scenario to this many days")
	c.Flags().BoolVar(&f.oracle, "oracle", false, "give controllers the truth")
	c.Flags().StringVarP(&f.out, "out", "o", "target/fleet-sim", "tables root")
	c.Flags().IntVarP(&f.jobs, "jobs", "j", runtime.GOMAXPROCS(0), "runs at once")
	c.Flags().StringVar(&f.trace, "trace", "", "a JSON-lines demand trace to run in place of the scenario's")
	c.Flags().StringArrayVar(&f.set, "set", nil, "set a controller field, Field=value or controller.Field=value")
}

func runCmd() *cobra.Command {
	var f runFlags
	var ctrl string
	c := &cobra.Command{
		Use:   "run",
		Short: "Run a controller on a scenario over seeds",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			rs, err := runAll(f, []string{ctrl})
			if err != nil {
				return err
			}
			scorecard(rs)
			return nil
		},
	}
	f.add(c)
	c.Flags().StringVarP(&ctrl, "controller", "c", "static", "controller")
	return c
}

func compareCmd() *cobra.Command {
	var f runFlags
	var ctrls string
	var oracleToo bool
	c := &cobra.Command{
		Use:   "compare",
		Short: "Run controllers on the same seeds and compare their scores pairwise",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			names := strings.Split(ctrls, ",")
			rs, err := runAll(f, names)
			if err != nil {
				return err
			}
			if oracleToo && !f.oracle {
				f.oracle = true
				ors, err := runAll(f, names)
				if err != nil {
					return err
				}
				rs = append(rs, ors...)
			}
			scorecard(rs)
			paired(rs)
			return nil
		},
	}
	f.add(c)
	c.Flags().StringVarP(&ctrls, "controllers", "c", "static,reactive", "controllers, the first the baseline")
	c.Flags().BoolVar(&oracleToo, "with-oracle", false, "also run each controller with the oracle")
	return c
}

func traceCmd() *cobra.Command {
	var scenario, out string
	var seed uint64
	var days float64
	c := &cobra.Command{
		Use:   "trace",
		Short: "Write a scenario's demand trace as JSON lines and summarize its load",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			sc, err := scenarioNamed(scenario, days)
			if err != nil {
				return err
			}
			tr, err := demand.Generate(sc.Demand, seed)
			if err != nil {
				return err
			}
			if out != "" {
				w, err := os.Create(out)
				if err != nil {
					return err
				}
				defer w.Close()
				if err := tr.WriteJSONL(w); err != nil {
					return err
				}
			}
			loads := demand.Rollup(tr)
			peakV, peakM, gb := 0, 0.0, 0.0
			for _, l := range loads {
				v, m := 0, 0.0
				for i := range l.Viewers {
					v += l.Viewers[i]
					m += l.Mbps[i]
				}
				peakV, peakM = max(peakV, v), max(peakM, m)
				gb += m * tr.Tick.Seconds() / 8 / 1000
			}
			joins := 0
			for _, s := range tr.Steps {
				for _, c := range s.Joins {
					joins += c.N
				}
			}
			fmt.Printf("%d streams, %d joins, peak %d viewers, peak %.0f Mbit/s, %.0f GB to viewers\n", len(tr.Streams), joins, peakV, peakM, gb)
			return nil
		},
	}
	c.Flags().StringVarP(&scenario, "scenario", "s", "week", "scenario name or YAML file")
	c.Flags().Uint64Var(&seed, "seed", 1, "seed")
	c.Flags().Float64Var(&days, "days", 0, "cut the scenario to this many days")
	c.Flags().StringVarP(&out, "out", "o", "", "JSON-lines file to write")
	return c
}

func listCmd() *cobra.Command {
	return &cobra.Command{
		Use:   "list",
		Short: "List the scenarios and controllers",
		Args:  cobra.NoArgs,
		Run: func(*cobra.Command, []string) {
			fmt.Println("scenarios:  ", strings.Join(sim.Scenarios(), " "))
			fmt.Println("controllers:", strings.Join(controllers.Names(), " "))
		},
	}
}

func scenarioNamed(name string, days float64) (*sim.Scenario, error) {
	var sc *sim.Scenario
	var err error
	if strings.HasSuffix(name, ".yaml") {
		var b []byte
		if b, err = os.ReadFile(name); err == nil {
			sc, err = sim.ParseScenario(b)
		}
	} else {
		sc, err = sim.LoadScenario(name)
	}
	if err != nil {
		return nil, err
	}
	if days > 0 {
		sc.Demand.Days = min(sc.Demand.Days, days)
	}
	return sc, nil
}

func parseSeeds(s string) ([]uint64, error) {
	var out []uint64
	for _, part := range strings.Split(s, ",") {
		a, b, isRange := strings.Cut(part, "..")
		lo, err := strconv.ParseUint(a, 10, 64)
		if err != nil {
			return nil, fmt.Errorf("seeds %q: %w", s, err)
		}
		hi := lo
		if isRange {
			if hi, err = strconv.ParseUint(b, 10, 64); err != nil || hi < lo {
				return nil, fmt.Errorf("seeds %q", s)
			}
		}
		for x := lo; x <= hi; x++ {
			out = append(out, x)
		}
	}
	return out, nil
}

// runAll runs each controller on each seed, sharing each seed's trace, and
// writes each run's tables and the results table.
func runAll(f runFlags, names []string) ([]*sim.Result, error) {
	seeds, err := parseSeeds(f.seeds)
	if err != nil {
		return nil, err
	}
	sc, err := scenarioNamed(f.scenario, f.days)
	if err != nil {
		return nil, err
	}
	sets := map[string][]string{}
	for _, n := range names {
		for _, kv := range f.set {
			if who, rest, ok := strings.Cut(kv, "."); ok && !strings.Contains(who, "=") {
				if who == n {
					sets[n] = append(sets[n], rest)
				}
			} else {
				sets[n] = append(sets[n], kv)
			}
		}
		if _, err := controllers.New(n, sets[n]...); err != nil {
			return nil, err
		}
	}
	type job struct {
		seed uint64
		name string
		i    int
	}
	traces := make([]*demand.Trace, len(seeds))
	if f.trace != "" {
		r, err := os.Open(f.trace)
		if err != nil {
			return nil, err
		}
		tr, err := demand.ReadJSONL(r)
		r.Close()
		if err != nil {
			return nil, err
		}
		for i := range traces {
			traces[i] = tr
		}
	}
	var jobs []job
	for i, seed := range seeds {
		for _, n := range names {
			jobs = append(jobs, job{seed, n, i})
		}
	}
	rs := make([]*sim.Result, len(jobs))
	errs := make([]error, len(jobs))
	var traceOnce = make([]sync.Once, len(seeds))
	sem := make(chan struct{}, max(1, f.jobs))
	var wg sync.WaitGroup
	start := time.Now()
	for k, j := range jobs {
		wg.Go(func() {
			sem <- struct{}{}
			defer func() { <-sem }()
			traceOnce[j.i].Do(func() {
				if traces[j.i] == nil {
					traces[j.i], errs[k] = demand.Generate(sc.Demand, j.seed)
				}
			})
			if traces[j.i] == nil {
				if errs[k] == nil {
					errs[k] = fmt.Errorf("seed %d: no trace", j.seed)
				}
				return
			}
			c, _ := controllers.New(j.name, sets[j.name]...)
			dir := filepath.Join(f.out, sc.Name, runName(j.name, f.oracle), strconv.FormatUint(j.seed, 10))
			rs[k], errs[k] = sim.Run(context.Background(), sc, c, sim.Options{Seed: j.seed, Oracle: f.oracle, Out: dir, Trace: traces[j.i]})
			if errs[k] != nil {
				errs[k] = fmt.Errorf("%s seed %d: %w", j.name, j.seed, errs[k])
			}
		})
	}
	wg.Wait()
	for _, err := range errs {
		if err != nil {
			return nil, err
		}
	}
	fmt.Fprintf(os.Stderr, "%d runs of %s in %s\n", len(jobs), sc.Name, time.Since(start).Round(time.Millisecond))
	dir := filepath.Join(f.out, sc.Name)
	if err := sim.WriteResults(dir, appendResults(dir, rs)); err != nil {
		return nil, err
	}
	fmt.Fprintf(os.Stderr, "tables under %s\n", dir)
	return rs, nil
}

// appendResults merges rs into the results already in dir, rs replacing
// runs of the same controller, oracle and seed.
func appendResults(dir string, rs []*sim.Result) []*sim.Result {
	old, _ := sim.ReadResults(dir)
	key := func(r *sim.Result) string { return fmt.Sprint(r.Controller, r.Oracle, r.Seed) }
	have := map[string]bool{}
	for _, r := range rs {
		have[key(r)] = true
	}
	out := slices.Clone(rs)
	for _, r := range old {
		if !have[key(r)] {
			out = append(out, r)
		}
	}
	slices.SortStableFunc(out, func(a, b *sim.Result) int { return strings.Compare(key(a), key(b)) })
	return out
}

func runName(ctrl string, oracle bool) string {
	if oracle {
		return ctrl + "-oracle"
	}
	return ctrl
}

func scorecard(rs []*sim.Result) {
	type agg struct {
		n                                      int
		score, cost, bad, vm, util, peak, wall float64
		lagP95, startP95                       float64
	}
	var order []string
	by := map[string]*agg{}
	for _, r := range rs {
		k := runName(r.Controller, r.Oracle)
		a, ok := by[k]
		if !ok {
			a = &agg{}
			by[k] = a
			order = append(order, k)
		}
		a.n++
		a.score += r.Score
		a.cost += r.Cost.Total().Amount
		a.bad += r.BadMinutes
		a.vm += r.ViewerMinutes
		a.util += r.Utilization
		a.peak += float64(r.PeakRelays)
		a.wall += r.StepWall.Seconds()
		a.lagP95 += r.LagP95
		a.startP95 += r.StartupP95
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(w, "controller\tseeds\tscore\tcost\tbad min\tbad %\tlag p95 s\tstartup p95 s\tpeak relays\tutil\tstep wall s\t")
	for _, k := range order {
		a := by[k]
		n := float64(a.n)
		fmt.Fprintf(w, "%s\t%d\t%.1f\t%.2f\t%.0f\t%.1f\t%.2f\t%.2f\t%.1f\t%.2f\t%.2f\t\n", k, a.n, a.score/n, a.cost/n, a.bad/n,
			100*a.bad/max(a.vm, 1), a.lagP95/n, a.startP95/n, a.peak/n, a.util/n, a.wall/n)
	}
	w.Flush()
}

// paired prints each controller's score less the baseline's per seed: the
// mean and a bootstrap 95% interval over seeds.
func paired(rs []*sim.Result) {
	if len(rs) == 0 {
		return
	}
	base := runName(rs[0].Controller, rs[0].Oracle)
	baseBy := map[uint64]float64{}
	var order []string
	diffs := map[string][]float64{}
	for _, r := range rs {
		if k := runName(r.Controller, r.Oracle); k == base {
			baseBy[r.Seed] = r.Score
		}
	}
	for _, r := range rs {
		k := runName(r.Controller, r.Oracle)
		b, ok := baseBy[r.Seed]
		if k == base || !ok {
			continue
		}
		if _, seen := diffs[k]; !seen {
			order = append(order, k)
		}
		diffs[k] = append(diffs[k], r.Score-b)
	}
	if len(order) == 0 {
		return
	}
	fmt.Printf("\nscore less %s, per seed:\n", base)
	w := tabwriter.NewWriter(os.Stdout, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(w, "controller\tseeds\tmean\t95% lo\t95% hi\twins\t")
	for _, k := range order {
		d := diffs[k]
		lo, hi := bootstrap(d)
		wins := 0
		for _, x := range d {
			if x < 0 {
				wins++
			}
		}
		fmt.Fprintf(w, "%s\t%d\t%.1f\t%.1f\t%.1f\t%d/%d\t\n", k, len(d), mean(d), lo, hi, wins, len(d))
	}
	w.Flush()
}

func mean(xs []float64) float64 {
	s := 0.0
	for _, x := range xs {
		s += x
	}
	return s / float64(len(xs))
}

// bootstrap is a 95% percentile interval of the mean of xs.
func bootstrap(xs []float64) (float64, float64) {
	if len(xs) < 2 {
		return math.NaN(), math.NaN()
	}
	r := rand.New(rand.NewPCG(0, 0))
	const n = 10000
	ms := make([]float64, n)
	for i := range ms {
		s := 0.0
		for range xs {
			s += xs[r.IntN(len(xs))]
		}
		ms[i] = s / float64(len(xs))
	}
	slices.Sort(ms)
	return ms[n*25/1000], ms[n*975/1000]
}
