// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package draw

import (
	"math"
	"slices"
	"testing"
)

func TestStreamsAreNamed(t *testing.T) {
	a, b, c := Stream(1, "a"), Stream(1, "a"), Stream(1, "b")
	x, y, z := a.Uint64(), b.Uint64(), c.Uint64()
	if x != y || x == z {
		t.Errorf("streams %d %d %d", x, y, z)
	}
}

func TestDraws(t *testing.T) {
	r := Stream(1, "test")
	for _, mean := range []float64{0.3, 4, 80} {
		var sum float64
		const n = 20000
		for range n {
			sum += float64(Poisson(r, mean))
		}
		if m := sum / n; math.Abs(m-mean)/mean > 0.03 {
			t.Errorf("Poisson(%v) mean %v", mean, m)
		}
	}
	var xs []float64
	for range 20001 {
		xs = append(xs, LogNormal(r, 25, 1))
	}
	slices.Sort(xs)
	if m := xs[len(xs)/2]; math.Abs(m-25)/25 > 0.05 {
		t.Errorf("LogNormal median %v", m)
	}
	tab := NewTable([]float64{1, 0, 3})
	var counts [3]int
	for range 40000 {
		counts[tab.Pick(r)]++
	}
	if counts[1] != 0 || math.Abs(float64(counts[2])/float64(counts[0])-3) > 0.2 {
		t.Errorf("Pick counts %v", counts)
	}
	if NewTable([]float64{0}).Pick(r) != -1 {
		t.Error("an empty table picked")
	}
}
