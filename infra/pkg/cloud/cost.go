// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"fmt"
	"math"
)

// Load is a node's month of service.
type Load struct {
	EgressMbps float64
	// Headroom is the egress bytes the node's pool absorbs free this Month
	// beyond the node's own allowance.
	Headroom uint64
	IPv6Only bool
}

// MonthlyCost is the cost of running an offer for a Month on term t under l.
func MonthlyCost(o Offer, t Term, l Load) (Money, error) {
	if t.Increment <= 0 {
		return Money{}, fmt.Errorf("cloud: term %q has no increment", t.Name)
	}
	cost := t.Rate.Amount * math.Ceil(float64(Month)/float64(t.Increment))
	if t.Increment > Month {
		cost = t.Rate.Amount * float64(Month) / float64(t.Increment)
	}
	if t.Cap != nil {
		if err := sameCurrency(t.Rate, *t.Cap); err != nil {
			return Money{}, err
		}
		cost = min(cost, t.Cap.Amount)
	}
	if t.Setup.Amount != 0 {
		if err := sameCurrency(t.Rate, t.Setup); err != nil {
			return Money{}, err
		}
		cost += t.Setup.Amount * float64(Month) / float64(max(t.Commitment, Month))
	}
	if o.IPv4 != nil && !l.IPv6Only {
		if err := sameCurrency(t.Rate, *o.IPv4); err != nil {
			return Money{}, err
		}
		cost += o.IPv4.Amount
	}
	if o.Traffic.Metered {
		egress := l.EgressMbps * 1e6 / 8 * Month.Seconds()
		billable := egress - float64(o.Traffic.Included) - float64(l.Headroom)
		if billable > 0 {
			if err := sameCurrency(t.Rate, o.Traffic.OveragePerGB); err != nil {
				return Money{}, err
			}
			cost += billable / 1e9 * o.Traffic.OveragePerGB.Amount
		}
	}
	return Money{Amount: cost, Currency: t.Rate.Currency}, nil
}

func sameCurrency(a, b Money) error {
	if a.Currency != b.Currency {
		return fmt.Errorf("cloud: mixed currencies %s and %s", a.Currency, b.Currency)
	}
	return nil
}

// FX converts money into a base currency.
type FX struct {
	Base string
	// Rates are units of Base per unit of each other currency.
	Rates map[string]float64
}

// Convert returns m in the base currency.
func (fx FX) Convert(m Money) (Money, error) {
	if m.Currency == fx.Base {
		return m, nil
	}
	r, ok := fx.Rates[m.Currency]
	if !ok {
		return Money{}, fmt.Errorf("cloud: no rate from %s to %s", m.Currency, fx.Base)
	}
	return Money{Amount: m.Amount * r, Currency: fx.Base}, nil
}
