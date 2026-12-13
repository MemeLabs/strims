// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"io"
	"testing"
)

// TestCluster clusters the snapshots' locations into a table that passes
// check.
func TestCluster(t *testing.T) {
	ps, err := points()
	if err != nil {
		t.Fatal(err)
	}
	as := cluster(ps)
	if err := check(as, ps); err != nil {
		t.Fatal(err)
	}
	if _, err := table(as, ps, io.Discard); err != nil {
		t.Fatal(err)
	}
}
