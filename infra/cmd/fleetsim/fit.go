// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"fmt"
	"io"
	"os"
	"text/tabwriter"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
	"github.com/spf13/cobra"
)

func fitCmd() *cobra.Command {
	var scenario, hold string
	var boots int
	var seed uint64
	var holdEta, holdShortfall, holdTail bool
	c := &cobra.Command{
		Use:   "fit POINTS",
		Short: "Fit the swarm model's stall curve, distance penalty and shortfall to strims-sim's wan_relay runs",
		Long: "Fit the swarm model's stall curve, distance penalty and shortfall to strims-sim's wan_relay runs.\n" +
			"POINTS is a JSON array or JSON lines of runs (sim.Point), - for stdin; the scenario's\n" +
			"other swarm knobs hold.",
		Args: cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			sc, err := scenarioNamed(scenario, 0)
			if err != nil {
				return err
			}
			ps, err := readPoints(args[0])
			if err != nil {
				return err
			}
			f, err := sim.FitSwarm(sc.Swarm, ps, sim.FitOptions{Boots: boots, Seed: seed, HoldEta: holdEta, HoldShortfall: holdShortfall, HoldTail: holdTail})
			if err != nil {
				return err
			}
			printFit(os.Stdout, sc, f, len(ps))
			if hold == "" {
				return nil
			}
			hps, err := readPoints(hold)
			if err != nil {
				return err
			}
			hs, err := f.Hold(sc.Swarm, hps, seed)
			if err != nil {
				return err
			}
			printHeld(os.Stdout, hs)
			return nil
		},
	}
	c.Flags().StringVarP(&scenario, "scenario", "s", "week", "scenario name or YAML file whose swarm knobs hold")
	c.Flags().StringVar(&hold, "hold", "", "points of runs held out of the fit, to predict")
	c.Flags().IntVar(&boots, "boots", 200, "refits to resampled runs for the intervals")
	c.Flags().BoolVar(&holdEta, "hold-eta", false, "keep the scenario's eta_rtt")
	c.Flags().BoolVar(&holdShortfall, "hold-shortfall", false, "keep the scenario's shortfall")
	c.Flags().BoolVar(&holdTail, "hold-tail", false, "keep the scenario's stall tail")
	c.Flags().Uint64Var(&seed, "seed", 1, "the resampling's seed")
	return c
}

func printFit(w io.Writer, sc *sim.Scenario, f *sim.SwarmFit, runs int) {
	sw := sc.Swarm
	fmt.Fprintf(w, "%d runs in %d cells; %s's knobs: knee %.3f width %.4f eta_rtt %v shortfall %.3f; held: uplink_use %.3f relay_use %.3f\n",
		runs, len(f.Cells), sc.Name, sw.Stall.Knee, sw.Stall.Width, sw.EtaRTT, sw.Shortfall, sw.UplinkUse, sw.RelayUse)
	fmt.Fprintf(w, "fit: knee %.3f [%.3f, %.3f]  width %.4f [%.4f, %.4f]  eta_rtt %v [%v, %v]  shortfall %.3f [%.3f, %.3f]  rmse %.4f\n",
		f.Knee, f.KneeCI[0], f.KneeCI[1], f.Width, f.WidthCI[0], f.WidthCI[1],
		f.EtaRTT.Round(time.Millisecond), f.EtaRTTCI[0].Round(time.Millisecond), f.EtaRTTCI[1].Round(time.Millisecond),
		f.Shortfall, f.ShortfallCI[0], f.ShortfallCI[1], f.RMSE)
	fmt.Fprintf(w, "     tail: share %.3f [%.3f, %.3f]  knee %.3f [%.3f, %.3f]  width %.4f [%.4f, %.4f]\n",
		f.Tail.Share, f.TailCI[0].Share, f.TailCI[1].Share, f.Tail.Knee, f.TailCI[0].Knee, f.TailCI[1].Knee,
		f.Tail.Width, f.TailCI[0].Width, f.TailCI[1].Width)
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
	fmt.Fprintln(tw, "audience\tviewer up\trelay\trelay Mbit/s\truns\tminutes\tobserved\tpredicted\tslack\tgot\tshort\t")
	for _, c := range f.Cells {
		fmt.Fprintf(tw, "%s\t%g\t%s\t%g\t%d\t%.0f\t%.3f\t%.3f\t%.3f\t%.3f\t%v\t\n",
			c.Audience, c.ViewerUpMbps, c.Relay, c.RelayMbps, c.Runs, c.Minutes, c.Observed, c.Predicted, c.Slack, c.Got, c.Short)
	}
	tw.Flush()
}

// readPoints reads points from a file, or stdin for -.
func readPoints(name string) ([]sim.Point, error) {
	if name == "-" {
		return sim.ReadPoints(os.Stdin)
	}
	f, err := os.Open(name)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	return sim.ReadPoints(f)
}

func printHeld(w io.Writer, hs []sim.HeldCell) {
	within := 0
	for _, h := range hs {
		if h.Within() {
			within++
		}
	}
	fmt.Fprintf(w, "\nheld-out cells: bad share, runs' and the fit's, with 95%% intervals; %d of %d within, rmse %.4f:\n",
		within, len(hs), sim.HeldRMSE(hs))
	tw := tabwriter.NewWriter(w, 0, 0, 2, ' ', tabwriter.AlignRight)
	fmt.Fprintln(tw, "audience\tviewer up\trelay\trelay Mbit/s\truns\tobserved\tlo\thi\tpredicted\tlo\thi\tslack\tshort\twithin\t")
	for _, h := range hs {
		fmt.Fprintf(tw, "%s\t%g\t%s\t%g\t%d\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%.3f\t%v\t%v\t\n",
			h.Audience, h.ViewerUpMbps, h.Relay, h.RelayMbps, h.Runs, h.Observed, h.ObservedCI[0], h.ObservedCI[1],
			h.Predicted, h.Band[0], h.Band[1], h.Slack, h.Short, h.Within())
	}
	tw.Flush()
}
