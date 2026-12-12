// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"time"
)

// Snapshot is the market data of a config's accounts at one time.
type Snapshot struct {
	AsOf     time.Time
	FX       FX
	Accounts []Account
}

// Account is one provider's market data.
type Account struct {
	Name         string
	Vendor       Vendor
	Features     Features
	Catalog      Catalog
	Availability Availability
}

// TakeSnapshot reads every provider's catalog and availability.
func TakeSnapshot(ctx context.Context, ps *Providers, asOf time.Time) (*Snapshot, error) {
	s := &Snapshot{AsOf: asOf, FX: ps.FX}
	for _, p := range ps.List {
		c, err := p.Catalog(ctx)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", p.Name(), err)
		}
		a, err := p.Availability(ctx)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", p.Name(), err)
		}
		s.Accounts = append(s.Accounts, Account{
			Name:         p.Name(),
			Vendor:       p.Vendor(),
			Features:     p.Features(),
			Catalog:      *c,
			Availability: *a,
		})
	}
	return s, nil
}

// WriteJSON writes s.
func (s *Snapshot) WriteJSON(w io.Writer) error {
	return json.NewEncoder(w).Encode(s)
}

// ReadSnapshot reads a snapshot WriteJSON wrote, refusing unknown fields.
func ReadSnapshot(r io.Reader) (*Snapshot, error) {
	d := json.NewDecoder(r)
	d.DisallowUnknownFields()
	var s Snapshot
	if err := d.Decode(&s); err != nil {
		return nil, fmt.Errorf("cloud: snapshot: %w", err)
	}
	return &s, nil
}
