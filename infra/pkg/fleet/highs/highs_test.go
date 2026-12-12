// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package highs

import (
	"context"
	"math"
	"testing"
)

func TestSolve(t *testing.T) {
	path, err := Find()
	if err != nil {
		t.Skip(err)
	}
	// min 3a + 2b + 5z: a + b >= 10, a <= 10z, b <= 4, a integer.
	var m Model
	a := m.Var(0, math.Inf(1), 3, Integer)
	b := m.Var(0, 4, 2, Continuous)
	z := m.Var(0, 1, 5, Binary)
	m.Row([]Term{{a, 1}, {b, 1}}, GE, 10)
	m.Row([]Term{{a, 1}, {z, -10}}, LE, 0)
	s, err := Solve(context.Background(), path, &m, Options{Gap: 1e-6})
	if err != nil {
		t.Fatal(err)
	}
	if s.Status != "Optimal" || s.Objective != 31 || s.Value(a) != 6 || s.Value(b) != 4 || s.Value(z) != 1 {
		t.Errorf("solution %+v", s)
	}

	m.Row([]Term{{a, 1}}, LE, 2)
	if _, err := Solve(context.Background(), path, &m, Options{}); err == nil {
		t.Error("infeasible model solved")
	}
}
