// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"context"
	"io"
	"os"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/spf13/cobra"
)

func snapshotCmd() *cobra.Command {
	var out string
	c := &cobra.Command{
		Use:   "snapshot",
		Short: "Write the accounts' catalogs and availability as a market snapshot",
		Args:  cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			ps, list, err := open()
			if err != nil {
				return err
			}
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
			defer cancel()
			s, err := cloud.TakeSnapshot(ctx, &cloud.Providers{List: list, FX: ps.FX}, time.Now().UTC())
			if err != nil {
				return err
			}
			var w io.Writer = os.Stdout
			if out != "" && out != "-" {
				f, err := os.Create(out)
				if err != nil {
					return err
				}
				defer f.Close()
				w = f
			}
			return s.WriteJSON(w)
		},
	}
	c.Flags().StringVarP(&out, "output", "o", "-", "file to write")
	return c
}
