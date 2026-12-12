// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"fmt"
	"io"
	"os"
	"text/tabwriter"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
	"github.com/spf13/cobra"
)

func fitCmd() *cobra.Command {
	var scenario string
	var boots int
	var seed uint64
	c := &cobra.Command{
		Use:   "fit POINTS",
		Short: "Fit the swarm model's stall curve and distance penalty to strims-sim's wan_relay runs",
		Long: "Fit the swarm model's stall curve and distance penalty to strims-sim's wan_relay runs.\n" +
			"POINTS is a JSON array or JSON lines of runs (sim.Point), - for stdin; the scenario's\n" +
			"other swarm knobs hold.",
		Args: cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			sc, err := scenarioNamed(scenario, 0)
			if err != nil {
				return err
			}
			var r io.Reader = os.Stdin
			if args[0] != "-" {
				f, err := os.Open(args[0])
				if err != nil {
					return err
				}
				defer f.Close()
				r = f
			}
			ps, err := sim.ReadPoints(r)
			if err != nil {
				return err
			}
			f, err := sim.FitSwarm(sc.Swarm, ps, boots, seed)
			if err != nil {
				return err
			}
			printFit(os.Stdout, sc, f, len(ps))
			return nil
		},
	}
	c.Flags().StringVarP(&scenario, "scenario", "s", "week", "scenario name or YAML file whose swarm knobs hold")
	c.Flags().IntVar(&boots, "boots", 200, "refits to resampled runs for the intervals")
	c.Flags().Uint64Var(&seed, "seed", 1, "the resampling's seed")
	return c
}

func printFit(w io.Writer, sc *sim.Scenario, f *sim.SwarmFit, runs int) {
	sw := sc.Swarm
	fmt.Fprintf(w, "%d runs in %d cells; %s's knobs: knee %.3f width %.4f eta_rtt %v\n",
		runs, len(f.Cells), sc.Name, sw.Stall.Knee, sw.Stall.Width, sw.EtaRTT)
	fmt.Fprintf(w, "fit: knee %.3f [%.3f, %.3f]  width %.4f [%.4f, %.4f]  eta_rtt %v [%v, %v]  rmse %.4f\n",
		f.Knee, f.KneeCI[0], f.KneeCI[1], f.Width, f.WidthCI[0], f.WidthCI[1],
		f.EtaRTT.Round(time.Millisecond), f.EtaRTTCI[0].Round(time.Millisecond), f.EtaRTTCI[1].Round(time.Millisecond), f.RMSE)
	if f.EtaRTT >= 1000*time.Second {
		fmt.Fprintln(w, "eta_rtt is at its search's bound: no distance penalty shows")
	}

	fmt.Fprintln(w, "\nrelay placements' own knees (Mbit/s at half the minutes bad), runs' and the fit's:")
	tw := tabwriter.NewWriter(w, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(tw, "audience\tviewer up\trelay\trtt ms\tknee\t95% lo\t95% hi\tfit knee\teta\teta fit\t")
	for _, r := range f.Rows {
		fmt.Fprintf(tw, "%s\t%g\t%s\t%d\t%.0f\t%.0f\t%.0f\t%.0f\t%.3f\t%.3f\t\n",
			r.Audience, r.ViewerUpMbps, r.Relay, r.RTT.Milliseconds(), r.KneeMbps, r.KneeCI[0], r.KneeCI[1], r.FitMbps, r.Eta, r.EtaFit)
	}
	tw.Flush()

	fmt.Fprintln(w, "\ncells: bad share of the viewers' steady minutes, runs' and the fit's:")
	tw = tabwriter.NewWriter(w, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(tw, "audience\tviewer up\trelay\trelay Mbit/s\truns\tminutes\tobserved\tpredicted\tslack\tshort\t")
	for _, c := range f.Cells {
		fmt.Fprintf(tw, "%s\t%g\t%s\t%g\t%d\t%.0f\t%.3f\t%.3f\t%.3f\t%v\t\n",
			c.Audience, c.ViewerUpMbps, c.Relay, c.RelayMbps, c.Runs, c.Minutes, c.Observed, c.Predicted, c.Slack, c.Short)
	}
	tw.Flush()
}
