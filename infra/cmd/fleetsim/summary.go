// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"cmp"
	"encoding/csv"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"text/tabwriter"

	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
	"github.com/spf13/cobra"
)

func summaryCmd() *cobra.Command {
	return &cobra.Command{
		Use:   "summary DIR...",
		Short: "Summarize the runs under directories by cell and arm: volume, cost per TB and per viewer-hour, quality, bills and plan mix",
		Args:  cobra.MinimumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			gs, err := summarize(args)
			if err != nil {
				return err
			}
			printSummary(os.Stdout, gs)
			return nil
		},
	}
}

// run is a run read back from its directory.
type run struct {
	job sim.Job
	// demandTB is what the viewers drew, relayTB what the relays sent.
	demandTB, relayTB float64
	bills             []bill
	// planHours are the relay-hours by account/plan.
	planHours map[string]float64
	// days is the run's length in days, and daily each account/plan's
	// egress and routing by hour of the run's days, for runs that record
	// them.
	days  float64
	daily map[string]*[24]hourSum
}

// hourSum is a plan's egress bytes, routed seconds and node-hours at an
// hour of the day.
type hourSum struct{ egress, routed, hours float64 }

// bill is an account's charges, in its currency.
type bill struct {
	account, currency string
	// nodes are its compute, setup and IPv4 charges.
	nodes, traffic float64
}

// group is a cell's runs of an arm.
type group struct {
	cell, arm string
	runs      []*run
}

// cost is the run's cost in the base currency.
func (r *run) cost() float64 {
	w := r.job.Row
	return w.ComputeCost + w.SetupCost + w.Ipv4Cost + w.TrafficCost
}

// bad is the run's bad viewer-minutes.
func (r *run) bad() float64 {
	w := r.job.Row
	return w.ShortfallMinutes + w.StallMinutes + w.StartupMinutes + w.OutageMinutes + w.ChurnMinutes + w.StrandedMinutes
}

// summarize reads the runs under dirs, each once, grouped by cell and arm.
func summarize(dirs []string) ([]*group, error) {
	seen := map[string]bool{}
	by := map[[2]string]*group{}
	for _, d := range dirs {
		err := filepath.WalkDir(d, func(p string, e fs.DirEntry, err error) error {
			if err != nil || e.IsDir() || e.Name() != "job.json" {
				return err
			}
			r, err := readRun(filepath.Dir(p))
			if err != nil {
				return fmt.Errorf("%s: %w", filepath.Dir(p), err)
			}
			if seen[r.job.K] {
				return nil
			}
			seen[r.job.K] = true
			k := [2]string{r.job.Cell, r.job.Arm}
			if by[k] == nil {
				by[k] = &group{cell: r.job.Cell, arm: r.job.Arm}
			}
			by[k].runs = append(by[k].runs, r)
			return nil
		})
		if err != nil {
			return nil, err
		}
	}
	if len(by) == 0 {
		return nil, fmt.Errorf("no runs (job.json) under %s", strings.Join(dirs, ", "))
	}
	var gs []*group
	for _, k := range slices.SortedFunc(maps.Keys(by), func(a, b [2]string) int {
		return cmp.Or(cmp.Compare(a[0], b[0]), cmp.Compare(a[1], b[1]))
	}) {
		g := by[k]
		slices.SortFunc(g.runs, func(a, b *run) int { return cmp.Compare(a.job.Seed, b.job.Seed) })
		gs = append(gs, g)
	}
	return gs, nil
}

// readRun reads a run's job.json and its tables' volume, bills and relays.
func readRun(dir string) (*run, error) {
	b, err := os.ReadFile(filepath.Join(dir, "job.json"))
	if err != nil {
		return nil, err
	}
	r := &run{planHours: map[string]float64{}, daily: map[string]*[24]hourSum{}}
	if err := json.Unmarshal(b, &r.job); err != nil {
		return nil, err
	}
	ticks, err := readCSV(dir, "fleet_ticks")
	if err != nil {
		return nil, err
	}
	var end, span float64
	for i, t := range ticks {
		end = num(t["t_s"])
		if i+1 < len(ticks) {
			span = num(ticks[i+1]["t_s"]) - end
		}
		r.demandTB += num(t["demand_mbps"]) * span / 8 / 1e6
		r.relayTB += num(t["egress_mbps"]) * span / 8 / 1e6
	}
	r.days = (end + span) / 86400
	relays, err := readCSV(dir, "fleet_relays")
	if err != nil {
		return nil, err
	}
	plans := map[[2]string]string{}
	for _, rl := range relays {
		plans[[2]string{rl["account"], rl["node"]}] = rl["account"] + "/" + rl["plan"]
		stop := end
		for _, k := range []string{"deleted_s", "failed_s"} {
			if v := rl[k]; v != "" {
				stop = num(v)
				break
			}
		}
		r.planHours[rl["account"]+"/"+rl["plan"]] += max(0, stop-num(rl["created_s"])) / 3600
	}
	hours, err := readCSV(dir, "fleet_relay_hours")
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return nil, err
	}
	for _, h := range hours {
		k := plans[[2]string{h["account"], h["node"]}]
		if r.daily[k] == nil {
			r.daily[k] = &[24]hourSum{}
		}
		x := &r.daily[k][int(num(h["hour"]))%24]
		x.egress += num(h["egress_bytes"])
		x.routed += num(h["routed_s"])
		x.hours++
	}
	bills, err := readCSV(dir, "fleet_bills")
	if err != nil {
		return nil, err
	}
	for _, bl := range bills {
		r.bills = append(r.bills, bill{account: bl["account"], currency: bl["currency"],
			nodes: num(bl["compute"]) + num(bl["setup"]) + num(bl["ipv4"]), traffic: num(bl["traffic"])})
	}
	return r, nil
}

// readCSV reads a run's plain table as rows by column name.
func readCSV(dir, name string) ([]map[string]string, error) {
	f, err := os.Open(filepath.Join(dir, name+".csv"))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	rd := csv.NewReader(f)
	head, err := rd.Read()
	if err != nil {
		return nil, fmt.Errorf("%s: %w", name, err)
	}
	var out []map[string]string
	for {
		rec, err := rd.Read()
		if err == io.EOF {
			return out, nil
		}
		if err != nil {
			return nil, fmt.Errorf("%s: %w", name, err)
		}
		row := make(map[string]string, len(head))
		for i, h := range head {
			row[h] = rec[i]
		}
		out = append(out, row)
	}
}

// num is a table's number; empty is 0.
func num(s string) float64 {
	x, _ := strconv.ParseFloat(s, 64)
	return x
}

func printSummary(w io.Writer, gs []*group) {
	tw := tabwriter.NewWriter(w, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(tw, "cell\tarm\tseeds\tdemand TB\trelay TB\tviewer h\tcost\ttraffic\tcost/TB\tcost/1000 viewer h\tbad %\tpeak relays\tutil\tscore\t")
	for _, g := range gs {
		var demand, relay, vm, cost, traffic, bad, peak, util, score float64
		for _, r := range g.runs {
			w := r.job.Row
			demand += r.demandTB
			relay += r.relayTB
			vm += w.ViewerMinutes
			cost += r.cost()
			traffic += w.TrafficCost
			bad += r.bad()
			peak += float64(w.PeakRelays)
			util += w.Utilization
			score += w.Score
		}
		n := float64(len(g.runs))
		fmt.Fprintf(tw, "%s\t%s\t%d\t%.1f\t%.1f\t%.0f\t%.2f\t%.2f\t%.2f\t%.2f\t%.2f\t%.1f\t%.2f\t%.1f\t\n", g.cell, g.arm, len(g.runs),
			demand/n, relay/n, vm/60/n, cost/n, traffic/n, cost/max(demand, 1e-9), 1000*cost/max(vm/60, 1), 100*bad/max(vm, 1),
			peak/n, util/n, score/n)
	}
	tw.Flush()
	for _, g := range gs {
		n := float64(len(g.runs))
		fmt.Fprintf(w, "\n%s %s, costs in %s:\n", g.cell, g.arm, g.runs[0].job.Row.Currency)
		type acct struct {
			currency       string
			nodes, traffic float64
		}
		accts := map[string]*acct{}
		hours := map[string]float64{}
		for _, r := range g.runs {
			for _, b := range r.bills {
				if accts[b.account] == nil {
					accts[b.account] = &acct{currency: b.currency}
				}
				accts[b.account].nodes += b.nodes / n
				accts[b.account].traffic += b.traffic / n
			}
			for k, h := range r.planHours {
				hours[k] += h / n
			}
		}
		var parts []string
		for _, a := range slices.Sorted(maps.Keys(accts)) {
			if x := accts[a]; x.nodes > 0.005 || x.traffic > 0.005 {
				parts = append(parts, fmt.Sprintf("%s %.2f + traffic %.2f %s", a, x.nodes, x.traffic, x.currency))
			}
		}
		fmt.Fprintf(w, "  bills: %s\n", strings.Join(parts, ", "))
		plans := slices.SortedFunc(maps.Keys(hours), func(a, b string) int { return cmp.Or(cmp.Compare(hours[b], hours[a]), cmp.Compare(a, b)) })
		total := 0.0
		for _, h := range hours {
			total += h
		}
		parts = parts[:0]
		for _, p := range plans[:min(len(plans), 8)] {
			parts = append(parts, fmt.Sprintf("%s %.0f", p, hours[p]))
		}
		fmt.Fprintf(w, "  relay-hours %.0f: %s\n", total, strings.Join(parts, ", "))
		printDaily(w, g, func(account string) bool { return accts[account] != nil && accts[account].traffic > 0.005 })
		for _, r := range g.runs {
			fmt.Fprintf(w, "  seed %d: demand %.1f TB, cost %.2f, bad %.2f %%\n", r.job.Seed, r.demandTB, r.cost(), 100*r.bad()/max(r.job.Row.ViewerMinutes, 1))
		}
	}
}

// printDaily prints, for each plan of a billed account that sent 0.1 TB
// or more a run, its egress a day by hour of the run's days, 0 at its
// start, and the share of its node-hours routed.
func printDaily(w io.Writer, g *group, billed func(account string) bool) {
	n := float64(len(g.runs))
	sum := map[string]*[24]hourSum{}
	var days float64
	for _, r := range g.runs {
		days += r.days / n
		for k, d := range r.daily {
			if sum[k] == nil {
				sum[k] = &[24]hourSum{}
			}
			for h, x := range d {
				sum[k][h].egress += x.egress / n
				sum[k][h].routed += x.routed / n
				sum[k][h].hours += x.hours / n
			}
		}
	}
	for _, k := range slices.Sorted(maps.Keys(sum)) {
		var tb float64
		for _, x := range sum[k] {
			tb += x.egress / 1e12
		}
		if account, _, _ := strings.Cut(k, "/"); !billed(account) || tb < 0.1 {
			continue
		}
		gb, routed := make([]string, 24), make([]string, 24)
		for h, x := range sum[k] {
			gb[h] = fmt.Sprintf("%.0f", x.egress/1e9/max(days, 1e-9))
			routed[h] = fmt.Sprintf("%.0f", 100*x.routed/max(3600*x.hours, 1e-9))
		}
		fmt.Fprintf(w, "  %s %.1f TB, by hour of the day from 0: GB a day %s; routed %% %s\n", k, tb, strings.Join(gb, " "), strings.Join(routed, " "))
	}
}
