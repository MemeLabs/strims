// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"context"
	"fmt"
	"io"
	"os"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/spf13/cobra"
)

func nodesCmd() *cobra.Command {
	c := &cobra.Command{Use: "nodes", Short: "Node CRUD"}
	c.AddCommand(
		&cobra.Command{
			Use:   "list",
			Short: "List every node of the selected providers",
			Args:  cobra.NoArgs,
			RunE: func(*cobra.Command, []string) error {
				return gather(func(ctx context.Context, p cloud.Provider) ([]*cloud.Node, error) {
					return p.List(ctx)
				}, func(_ *cloud.Providers, res map[string][]*cloud.Node) {
					w := table("PROVIDER", "ID", "NAME", "LOCATION", "PLAN", "STATE", "IPV4", "MANAGED", "CREATED", "PAID THROUGH", "LABELS")
					for _, name := range sorted(res) {
						for _, n := range res[name] {
							nodeRow(w, n)
						}
					}
					w.Flush()
				})
			},
		},
		nodeCmd("get ID", "Show a node", func(ctx context.Context, p cloud.Provider, id string) (*cloud.Node, error) {
			return p.Get(ctx, id)
		}),
		nodeCmd("wait ID", "Wait for a node to run", func(ctx context.Context, p cloud.Provider, id string) (*cloud.Node, error) {
			n, d, err := cloud.WaitRunning(ctx, p, id)
			if err == nil {
				fmt.Fprintf(os.Stderr, "running after %s\n", d.Round(time.Second))
			}
			return n, err
		}),
		nodeCmd("delete ID", "Delete a managed node", func(ctx context.Context, p cloud.Provider, id string) (*cloud.Node, error) {
			return nil, p.Delete(ctx, id)
		}),
		labelCmd(),
		createCmd(),
	)
	return c
}

func nodeCmd(use, short string, f func(context.Context, cloud.Provider, string) (*cloud.Node, error)) *cobra.Command {
	return &cobra.Command{
		Use:   use,
		Short: short,
		Args:  cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			_, p, err := one()
			if err != nil {
				return err
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Minute)
			defer cancel()
			n, err := f(ctx, p, args[0])
			if err != nil {
				return err
			}
			return showNode(n)
		},
	}
}

func showNode(n *cloud.Node) error {
	if n == nil {
		return nil
	}
	if asJSON {
		return printJSON(n)
	}
	w := table("PROVIDER", "ID", "NAME", "LOCATION", "PLAN", "STATE", "IPV4", "MANAGED", "CREATED", "PAID THROUGH", "LABELS")
	nodeRow(w, n)
	return w.Flush()
}

func nodeRow(w io.Writer, n *cloud.Node) {
	var ips []string
	for _, a := range n.IPv4 {
		ips = append(ips, a.String())
	}
	var labels []string
	for _, k := range sorted(n.Labels) {
		labels = append(labels, k+"="+n.Labels[k])
	}
	row(w, n.Provider, n.ID, n.Name, n.Location, n.Plan, n.State, or(strings.Join(ips, ","), "-"), n.Managed,
		ts(n.CreatedAt), ts(n.PaidThrough), or(strings.Join(labels, ","), "-"))
}

func or(s, d string) string {
	if s == "" {
		return d
	}
	return s
}

func parseLabels(kvs []string) (map[string]string, error) {
	labels := map[string]string{}
	for _, kv := range kvs {
		k, v, ok := strings.Cut(kv, "=")
		if !ok {
			return nil, fmt.Errorf("label %q is not key=value", kv)
		}
		labels[k] = v
	}
	return labels, nil
}

func labelCmd() *cobra.Command {
	return &cobra.Command{
		Use:   "label ID [KEY=VALUE...]",
		Short: "Replace a managed node's labels",
		Args:  cobra.MinimumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			_, p, err := one()
			if err != nil {
				return err
			}
			labels, err := parseLabels(args[1:])
			if err != nil {
				return err
			}
			ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
			defer cancel()
			n, err := p.SetLabels(ctx, args[0], labels)
			if err != nil {
				return err
			}
			return showNode(n)
		},
	}
}

func createCmd() *cobra.Command {
	var (
		spec     cloud.NodeSpec
		keys     []string
		userData string
		labels   []string
		wait     bool
	)
	c := &cobra.Command{
		Use:   "create",
		Short: "Create a node",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			_, p, err := one()
			if err != nil {
				return err
			}
			for _, k := range keys {
				b, err := os.ReadFile(k)
				if err != nil {
					return err
				}
				spec.SSHKeys = append(spec.SSHKeys, strings.TrimSpace(string(b)))
			}
			if userData != "" {
				if spec.UserData, err = os.ReadFile(userData); err != nil {
					return err
				}
			}
			if spec.Labels, err = parseLabels(labels); err != nil {
				return err
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Minute)
			defer cancel()
			n, err := p.Create(ctx, spec)
			if err != nil {
				showNode(n)
				return err
			}
			if wait {
				var d time.Duration
				if n, d, err = cloud.WaitRunning(ctx, p, n.ID); err != nil {
					return err
				}
				fmt.Fprintf(os.Stderr, "running after %s\n", d.Round(time.Second))
			}
			return showNode(n)
		},
	}
	f := c.Flags()
	f.StringVar(&spec.Name, "name", "", "node name")
	f.StringVar(&spec.Location, "location", "", "location ID")
	f.StringVar(&spec.Plan, "plan", "", "plan ID")
	f.StringVar(&spec.Term, "term", "", "billing term; empty is the offer's first")
	f.StringVar(&spec.Image, "image", "", "image; empty is "+cloud.DefaultImage)
	f.StringArrayVar(&keys, "ssh-key", nil, "authorized public key file")
	f.StringVar(&userData, "user-data", "", "cloud-init user data file")
	f.StringArrayVar(&labels, "label", nil, "KEY=VALUE label")
	f.BoolVar(&spec.NoIPv4, "no-ipv4", false, "no public IPv4 address")
	f.StringVar(&spec.Firewall, "firewall", "", "vendor firewall name")
	f.BoolVar(&wait, "wait", false, "wait until the node runs")
	for _, name := range []string{"name", "location", "plan"} {
		c.MarkFlagRequired(name)
	}
	return c
}
