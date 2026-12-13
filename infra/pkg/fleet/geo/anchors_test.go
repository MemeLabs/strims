// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package geo

import (
	"math"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud/snapshots"
)

// TestAnchorsCoverTheSnapshots holds the table to Route53's quota and
// precision, and to MaxAnchorKm from every snapshot's locations.
func TestAnchorsCoverTheSnapshots(t *testing.T) {
	if len(Anchors) == 0 || len(Anchors) > MaxAnchors {
		t.Errorf("%d anchors, want 1 to %d", len(Anchors), MaxAnchors)
	}
	seen := map[Anchor]bool{}
	for _, a := range Anchors {
		if math.Round(a.Lat*100)/100 != a.Lat || math.Round(a.Lng*100)/100 != a.Lng || seen[a] {
			t.Errorf("anchor %v: not two decimals, or twice", a)
		}
		seen[a] = true
	}
	for _, name := range snapshots.Names() {
		s, err := snapshots.Read(name)
		if err != nil {
			t.Fatal(err)
		}
		for _, acct := range s.Accounts {
			for _, l := range acct.Catalog.Locations {
				if a, km := nearest(Anchors, l.Lat, l.Lng); km > MaxAnchorKm {
					t.Errorf("%s %s:%s is %.0f km from its anchor %v; run go generate ./infra/pkg/fleet/geo", name, acct.Name, l.ID, km, a)
				}
			}
		}
	}
}

func TestAnchorOf(t *testing.T) {
	for _, a := range Anchors {
		if got := AnchorOf(a.Lat+0.01, a.Lng-0.01); got != a {
			t.Errorf("AnchorOf beside %v is %v", a, got)
		}
	}
}
