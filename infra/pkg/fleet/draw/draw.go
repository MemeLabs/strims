// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package draw is the fleet sim's seeded random draws.
package draw

import (
	"hash/fnv"
	"math"
	"math/rand/v2"
	"sort"
)

// Stream returns the generator named name under seed: streams of one seed
// with different names are independent.
func Stream(seed uint64, name string) *rand.Rand {
	h := fnv.New64a()
	h.Write([]byte(name))
	return rand.New(rand.NewPCG(seed, h.Sum64()))
}

// Poisson draws a count with the given mean.
func Poisson(r *rand.Rand, mean float64) int {
	switch {
	case mean <= 0:
		return 0
	case mean < 30:
		l, k, p := math.Exp(-mean), 0, 1.0
		for {
			p *= r.Float64()
			if p <= l {
				return k
			}
			k++
		}
	default:
		return max(0, int(math.Round(mean+math.Sqrt(mean)*r.NormFloat64())))
	}
}

// LogNormal draws a value with the given median and log-scale sigma.
func LogNormal(r *rand.Rand, median, sigma float64) float64 {
	return median * math.Exp(sigma*r.NormFloat64())
}

// Exp draws an exponential value with the given mean.
func Exp(r *rand.Rand, mean float64) float64 {
	return mean * r.ExpFloat64()
}

// Table picks indices in proportion to weights.
type Table struct {
	cum []float64
}

// NewTable returns a table over weights; a table of no positive weight picks
// nothing.
func NewTable(weights []float64) Table {
	t := Table{cum: make([]float64, len(weights))}
	var sum float64
	for i, w := range weights {
		sum += max(w, 0)
		t.cum[i] = sum
	}
	return t
}

// Empty is true when the table has no positive weight.
func (t Table) Empty() bool { return len(t.cum) == 0 || t.cum[len(t.cum)-1] <= 0 }

// Pick draws an index; -1 if the table is empty.
func (t Table) Pick(r *rand.Rand) int {
	if t.Empty() {
		return -1
	}
	x := r.Float64() * t.cum[len(t.cum)-1]
	i := sort.SearchFloat64s(t.cum, x)
	for i < len(t.cum)-1 && t.cum[i] <= x {
		i++
	}
	return i
}
