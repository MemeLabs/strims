// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Command cloudctl exercises infra/pkg/cloud against the configured accounts.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"slices"
	"strings"
	"text/tabwriter"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	_ "github.com/MemeLabs/strims/infra/pkg/cloud/drivers"
	"github.com/spf13/cobra"
)

var (
	configPath   string
	providerName string
	asJSON       bool
)

func main() {
	root := &cobra.Command{
		Use:           "cloudctl",
		Short:         "Exercise infra/pkg/cloud against the configured accounts",
		SilenceUsage:  true,
		SilenceErrors: true,
	}
	root.PersistentFlags().StringVar(&configPath, "config", cloud.ConfigPath(), "config file")
	root.PersistentFlags().StringVarP(&providerName, "provider", "p", "", "only this provider")
	root.PersistentFlags().BoolVar(&asJSON, "json", false, "print JSON")
	root.AddCommand(nodesCmd(), catalogCmd(), availabilityCmd(), usageCmd(), snapshotCmd())
	if err := root.Execute(); err != nil {
		fmt.Fprintln(os.Stderr, "cloudctl:", err)
		os.Exit(1)
	}
}

func open() (*cloud.Providers, []cloud.Provider, error) {
	c, err := cloud.LoadConfig(configPath)
	if err != nil {
		return nil, nil, err
	}
	ps, err := cloud.Open(c)
	if err != nil {
		return nil, nil, err
	}
	if providerName == "" {
		return ps, ps.List, nil
	}
	p := ps.Get(providerName)
	if p == nil {
		return nil, nil, fmt.Errorf("no provider %q", providerName)
	}
	return ps, []cloud.Provider{p}, nil
}

func one() (*cloud.Providers, cloud.Provider, error) {
	if providerName == "" {
		return nil, nil, errors.New("--provider is required")
	}
	ps, list, err := open()
	if err != nil {
		return nil, nil, err
	}
	return ps, list[0], nil
}

// gather runs f on every selected provider and prints what it returns with
// show, or as JSON.
func gather[T any](f func(context.Context, cloud.Provider) (T, error), show func(*cloud.Providers, map[string]T)) error {
	ps, list, err := open()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	res, err := cloud.Gather(ctx, list, f)
	if asJSON {
		if err := printJSON(res); err != nil {
			return err
		}
	} else {
		show(ps, res)
	}
	return err
}

func printJSON(v any) error {
	e := json.NewEncoder(os.Stdout)
	e.SetIndent("", "  ")
	return e.Encode(v)
}

func table(header ...string) *tabwriter.Writer {
	w := tabwriter.NewWriter(os.Stdout, 0, 0, 2, ' ', 0)
	fmt.Fprintln(w, strings.Join(header, "\t"))
	return w
}

func row(w io.Writer, cols ...any) {
	s := make([]string, len(cols))
	for i, c := range cols {
		s[i] = fmt.Sprint(c)
	}
	fmt.Fprintln(w, strings.Join(s, "\t"))
}

func sorted[T any](m map[string]T) []string {
	return slices.Sorted(maps.Keys(m))
}

func tb(bytes uint64) string { return fmt.Sprintf("%.2f", float64(bytes)/1e12) }

func money(ps *cloud.Providers, m *cloud.Money) string {
	if m == nil {
		return "-"
	}
	c, err := ps.FX.Convert(*m)
	if err != nil {
		return fmt.Sprintf("%.4g %s", m.Amount, m.Currency)
	}
	return fmt.Sprintf("%.4g", c.Amount)
}

func ts(t time.Time) string {
	if t.IsZero() {
		return "-"
	}
	return t.UTC().Format("2006-01-02 15:04")
}

func dur(d time.Duration) string {
	switch {
	case d == 0:
		return "-"
	case d%cloud.Month == 0:
		return fmt.Sprintf("%dmo", d/cloud.Month)
	case d%time.Hour == 0:
		return fmt.Sprintf("%dh", d/time.Hour)
	}
	return d.String()
}
