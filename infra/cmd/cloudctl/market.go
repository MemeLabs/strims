// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"context"
	"fmt"
	"math"
	"slices"
	"strings"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/spf13/cobra"
)

func catalogCmd() *cobra.Command {
	var location, plan string
	c := &cobra.Command{
		Use:   "catalog",
		Short: "List offers by monthly cost",
		Long: "List offers by monthly cost in the config's currency. FULL is a month at the plan's\n" +
			"measured egress, or at its NIC speed (marked ~) when unmeasured.",
		Args: cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			return gather(func(ctx context.Context, p cloud.Provider) (*cloud.Catalog, error) {
				c, err := p.Catalog(ctx)
				if err != nil {
					return nil, err
				}
				f := *c
				f.Offers = slices.DeleteFunc(slices.Clone(c.Offers), func(o cloud.Offer) bool {
					return location != "" && o.Location != location || plan != "" && o.Plan != plan
				})
				return &f, nil
			}, func(ps *cloud.Providers, res map[string]*cloud.Catalog) {
				showCatalog(ps, res)
			})
		},
	}
	c.Flags().StringVar(&location, "location", "", "only this location")
	c.Flags().StringVar(&plan, "plan", "", "only this plan")
	return c
}

type offerRow struct {
	provider string
	plan     cloud.Plan
	offer    cloud.Offer
	term     cloud.Term
	month    float64
	full     string
}

func showCatalog(ps *cloud.Providers, res map[string]*cloud.Catalog) {
	var rows []offerRow
	for _, name := range sorted(res) {
		c := res[name]
		plans := map[string]cloud.Plan{}
		for _, p := range c.Plans {
			plans[p.ID] = p
		}
		for _, o := range c.Offers {
			p := plans[o.Plan]
			for _, t := range o.Terms {
				r := offerRow{provider: name, plan: p, offer: o, term: t, month: math.NaN(), full: "-"}
				if m, err := cloud.MonthlyCost(o, t, cloud.Load{}); err == nil {
					if c, err := ps.FX.Convert(m); err == nil {
						r.month = c.Amount
					}
				}
				mbps, mark := float64(p.NICMbps), "~"
				if p.Capacity != nil && p.Capacity.EgressMbps > 0 {
					mbps, mark = p.Capacity.EgressMbps, ""
				}
				if mbps > 0 {
					if m, err := cloud.MonthlyCost(o, t, cloud.Load{EgressMbps: mbps}); err == nil {
						r.full = mark + money(ps, &m)
					}
				}
				rows = append(rows, r)
			}
		}
	}
	slices.SortStableFunc(rows, func(a, b offerRow) int {
		switch {
		case a.month < b.month || math.IsNaN(b.month) && !math.IsNaN(a.month):
			return -1
		case a.month > b.month || math.IsNaN(a.month) && !math.IsNaN(b.month):
			return 1
		}
		return 0
	})
	w := table("PROVIDER", "PLAN", "LOCATION", "CPUS", "MEM GIB", "NIC", "EGRESS", "KPPS", "TERM", "RATE", "PER", "MONTH "+ps.FX.Base,
		"INCL TB", "OVER/TB", "FULL", "LEAD", "UNTIL")
	for _, r := range rows {
		cpus := fmt.Sprint(r.plan.CPUs)
		if r.plan.DedicatedCPU {
			cpus += "d"
		}
		egress, kpps := "-", "-"
		if r.plan.Capacity != nil {
			egress, kpps = fmt.Sprint(r.plan.Capacity.EgressMbps), fmt.Sprint(r.plan.Capacity.EgressKpps)
		}
		incl, over := "∞", "-"
		if r.offer.Traffic.Metered {
			incl = tb(r.offer.Traffic.Included)
			o := r.offer.Traffic.OveragePerGB
			o.Amount *= 1000
			over = money(ps, &o)
		}
		month := "-"
		if !math.IsNaN(r.month) {
			month = fmt.Sprintf("%.4g", r.month)
		}
		until := "-"
		if !r.offer.UnavailableAfter.IsZero() {
			until = r.offer.UnavailableAfter.Format("2006-01-02")
		}
		row(w, r.provider, r.plan.ID, r.offer.Location, cpus, fmt.Sprintf("%.3g", float64(r.plan.MemoryMiB)/1024), or0(r.plan.NICMbps),
			egress, kpps, r.term.Name, fmt.Sprintf("%.4g %s", r.term.Rate.Amount, r.term.Rate.Currency), dur(r.term.Increment),
			month, incl, over, r.full, dur(r.offer.LeadTime.P50), until)
	}
	w.Flush()
}

func or0(n int) string {
	if n == 0 {
		return "-"
	}
	return fmt.Sprint(n)
}

func availabilityCmd() *cobra.Command {
	return &cobra.Command{
		Use:   "availability",
		Short: "List orderable plans by location and quotas",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			return gather(func(ctx context.Context, p cloud.Provider) (*cloud.Availability, error) {
				return p.Availability(ctx)
			}, func(_ *cloud.Providers, res map[string]*cloud.Availability) {
				w := table("PROVIDER", "LOCATION", "ORDERABLE")
				for _, name := range sorted(res) {
					by := map[string][]string{}
					for _, at := range res[name].Orderable {
						by[at.Location] = append(by[at.Location], at.Plan)
					}
					for _, l := range sorted(by) {
						slices.Sort(by[l])
						row(w, name, l, strings.Join(by[l], " "))
					}
				}
				w.Flush()
				fmt.Println()
				w = table("PROVIDER", "LOCATION", "RESOURCE", "USED", "LIMIT", "SOURCE")
				for _, name := range sorted(res) {
					for _, q := range res[name].Quotas {
						src := "api"
						if q.FromConfig {
							src = "config"
						}
						row(w, name, or(q.Location, "*"), q.Resource, q.Used, q.Limit, src)
					}
				}
				w.Flush()
			})
		},
	}
}

func usageCmd() *cobra.Command {
	return &cobra.Command{
		Use:   "usage",
		Short: "Show this billing period's traffic and charges",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			return gather(func(ctx context.Context, p cloud.Provider) (*cloud.Usage, error) {
				return p.Usage(ctx)
			}, func(ps *cloud.Providers, res map[string]*cloud.Usage) {
				w := table("PROVIDER", "PERIOD START", "PERIOD END", "ACCRUED "+ps.FX.Base, "BALANCE "+ps.FX.Base)
				for _, name := range sorted(res) {
					u := res[name]
					row(w, name, ts(u.PeriodStart), ts(u.PeriodEnd), money(ps, u.Accrued), money(ps, u.Balance))
				}
				w.Flush()
				fmt.Println()
				w = table("PROVIDER", "POOL", "OF", "USED TB", "INCL TB", "OVER/TB "+ps.FX.Base)
				for _, name := range sorted(res) {
					for _, p := range res[name].Pools {
						o := p.OveragePerGB
						o.Amount *= 1000
						row(w, name, p.Scope, or(p.Node+p.Location, "*"), tb(p.Used), tb(p.Included), money(ps, &o))
					}
				}
				w.Flush()
			})
		},
	}
}
