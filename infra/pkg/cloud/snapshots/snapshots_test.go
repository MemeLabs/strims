// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package snapshots

import "testing"

func TestLatestReads(t *testing.T) {
	s, err := Latest()
	if err != nil {
		t.Fatal(err)
	}
	if s.AsOf.IsZero() || len(s.Accounts) == 0 {
		t.Fatalf("snapshot %v has %d accounts", s.AsOf, len(s.Accounts))
	}
	for _, a := range s.Accounts {
		if len(a.Catalog.Offers) == 0 {
			t.Errorf("%s has no offers", a.Name)
		}
	}
}
