// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"fmt"
	"math"
	"time"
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
	return Cost(o, t, Month, l)
}

// Cost is the cost over a Month of running an offer for d of it on term t
// under l, l's egress flowing while it runs: the increments d starts, or
// the Month's share of its commitment's, the setup over the commitment,
// and IPv4 and the traffic allowance while the node exists.
func Cost(o Offer, t Term, d time.Duration, l Load) (Money, error) {
	if t.Increment <= 0 {
		return Money{}, fmt.Errorf("cloud: term %q has no increment", t.Name)
	}
	if t.Cap != nil {
		if err := sameCurrency(t.Rate, *t.Cap); err != nil {
			return Money{}, err
		}
	}
	d = min(d, Month)
	exists := max(d, min(t.Commitment, Month))
	var cost float64
	if t.Increment > Month {
		cost = t.Rate.Amount * float64(Month) / float64(t.Increment)
		if t.Cap != nil {
			cost = min(cost, t.Cap.Amount)
		}
	} else {
		cost = termCharge(t, int(math.Ceil(float64(exists)/float64(t.Increment))))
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
		cost += ipv4Charge(*o.IPv4, exists)
	}
	egress := l.EgressMbps * 1e6 / 8 * d.Seconds()
	if over := overage(o.Traffic, egress, allowance(o.Traffic, exists)+float64(l.Headroom)); over > 0 {
		if err := sameCurrency(t.Rate, o.Traffic.OveragePerGB); err != nil {
			return Money{}, err
		}
		cost += over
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
