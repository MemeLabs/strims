// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package highs builds mixed-integer linear programs and solves them with
// the pinned HiGHS binary (hack/highs/install.sh) on one thread, so the
// same model gives the same solution.
package highs

import (
	"bufio"
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
)

// Version is the HiGHS release Solve runs.
const Version = "1.16.1"

// Kind is a variable's domain.
type Kind uint8

const (
	Continuous Kind = iota
	Integer
	Binary
)

// Var is a model's variable.
type Var int

// Term is a coefficient on a variable.
type Term struct {
	V Var
	C float64
}

// Sense is a constraint's relation.
type Sense string

const (
	LE Sense = "<="
	GE Sense = ">="
	EQ Sense = "="
)

type row struct {
	terms []Term
	sense Sense
	rhs   float64
}

// Model is a minimization.
type Model struct {
	lo, hi, cost []float64
	kind         []Kind
	rows         []row
}

// Var adds a variable with bounds, objective cost and kind.
func (m *Model) Var(lo, hi, cost float64, k Kind) Var {
	if k == Binary {
		lo, hi = max(lo, 0), min(hi, 1)
	}
	m.lo, m.hi, m.cost, m.kind = append(m.lo, lo), append(m.hi, hi), append(m.cost, cost), append(m.kind, k)
	return Var(len(m.lo) - 1)
}

// AddCost adds to a variable's objective cost.
func (m *Model) AddCost(v Var, c float64) { m.cost[v] += c }

// Row adds a constraint.
func (m *Model) Row(terms []Term, s Sense, rhs float64) {
	if len(terms) > 0 {
		m.rows = append(m.rows, row{terms, s, rhs})
	}
}

// Vars is the model's variable count.
func (m *Model) Vars() int { return len(m.lo) }

func num(x float64) string { return strconv.FormatFloat(x, 'g', 12, 64) }

func bound(x float64) string {
	switch {
	case math.IsInf(x, 1):
		return "+inf"
	case math.IsInf(x, -1):
		return "-inf"
	}
	return num(x)
}

func writeTerms(w *bufio.Writer, ts []Term) {
	n := 0
	for _, t := range ts {
		if t.C == 0 {
			continue
		}
		switch {
		case t.C < 0:
			w.WriteString(" - ")
		case n > 0:
			w.WriteString(" + ")
		default:
			w.WriteString(" ")
		}
		w.WriteString(num(math.Abs(t.C)))
		fmt.Fprintf(w, " x%d", t.V)
		n++
		if n%8 == 0 {
			w.WriteString("\n")
		}
	}
	if n == 0 {
		fmt.Fprintf(w, " 0 x%d", 0)
	}
}

// WriteLP writes the model in the CPLEX LP format.
func (m *Model) WriteLP(out io.Writer) error {
	w := bufio.NewWriter(out)
	w.WriteString("Minimize\n obj:")
	var obj []Term
	for i, c := range m.cost {
		obj = append(obj, Term{Var(i), c})
	}
	writeTerms(w, obj)
	w.WriteString("\nSubject To\n")
	for i, r := range m.rows {
		fmt.Fprintf(w, " r%d:", i)
		writeTerms(w, r.terms)
		fmt.Fprintf(w, " %s %s\n", r.sense, num(r.rhs))
	}
	w.WriteString("Bounds\n")
	for i := range m.lo {
		if m.kind[i] == Binary && m.lo[i] == 0 && m.hi[i] == 1 {
			continue
		}
		fmt.Fprintf(w, " %s <= x%d <= %s\n", bound(m.lo[i]), i, bound(m.hi[i]))
	}
	for _, k := range []Kind{Integer, Binary} {
		var vs []string
		for i := range m.kind {
			if m.kind[i] == k {
				vs = append(vs, "x"+strconv.Itoa(i))
			}
		}
		if len(vs) == 0 {
			continue
		}
		w.WriteString(map[Kind]string{Integer: "General\n", Binary: "Binary\n"}[k])
		for i := 0; i < len(vs); i += 16 {
			w.WriteString(" " + strings.Join(vs[i:min(i+16, len(vs))], " ") + "\n")
		}
	}
	w.WriteString("End\n")
	return w.Flush()
}

// Options bound a solve. A solve has no wall-clock limit, so its answer
// depends on the model alone.
type Options struct {
	// Gap is the relative MIP gap to stop at.
	Gap float64
	// AbsGap is the absolute MIP gap to stop at.
	AbsGap float64
	// MaxNodes bounds the branch-and-bound nodes; 0 is no bound.
	MaxNodes int
}

// Solution is a solve's outcome.
type Solution struct {
	// Status is HiGHS's model status, such as Optimal.
	Status    string
	Objective float64
	X         []float64
}

// Value is a variable's value.
func (s *Solution) Value(v Var) float64 { return s.X[v] }

// ErrNoSolution is a solve that found no feasible point.
var ErrNoSolution = errors.New("highs: no feasible solution")

// Solve runs the binary at path on m.
func Solve(ctx context.Context, path string, m *Model, o Options) (*Solution, error) {
	if m.Vars() == 0 {
		return &Solution{Status: "Optimal"}, nil
	}
	dir, err := os.MkdirTemp("", "highs-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(dir)
	var lp bytes.Buffer
	if err := m.WriteLP(&lp); err != nil {
		return nil, err
	}
	opts := fmt.Sprintf("threads = 1\nrandom_seed = 0\noutput_flag = false\nmip_rel_gap = %s\n", num(o.Gap))
	if o.AbsGap > 0 {
		opts += fmt.Sprintf("mip_abs_gap = %s\n", num(o.AbsGap))
	}
	if o.MaxNodes > 0 {
		opts += fmt.Sprintf("mip_max_nodes = %d\n", o.MaxNodes)
	}
	for name, b := range map[string][]byte{"model.lp": lp.Bytes(), "options.txt": []byte(opts)} {
		if err := os.WriteFile(filepath.Join(dir, name), b, 0o644); err != nil {
			return nil, err
		}
	}
	cmd := exec.CommandContext(ctx, path, "--model_file", "model.lp", "--options_file", "options.txt", "--solution_file", "solution.txt")
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		return nil, fmt.Errorf("highs: %w: %s", err, bytes.TrimSpace(out))
	}
	f, err := os.Open(filepath.Join(dir, "solution.txt"))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	return parseSolution(f, m.Vars())
}

func parseSolution(r io.Reader, n int) (*Solution, error) {
	sc := bufio.NewScanner(r)
	sc.Buffer(make([]byte, 1<<20), 1<<20)
	s := &Solution{X: make([]float64, n)}
	feasible := false
	for sc.Scan() {
		line := sc.Text()
		switch {
		case line == "Model status":
			if sc.Scan() {
				s.Status = sc.Text()
			}
		case line == "# Primal solution values":
			if sc.Scan() {
				feasible = sc.Text() == "Feasible"
			}
		case strings.HasPrefix(line, "Objective "):
			s.Objective, _ = strconv.ParseFloat(strings.TrimPrefix(line, "Objective "), 64)
		case strings.HasPrefix(line, "# Columns "):
			k, _ := strconv.Atoi(strings.TrimPrefix(line, "# Columns "))
			for range k {
				if !sc.Scan() {
					break
				}
				name, val, _ := strings.Cut(sc.Text(), " ")
				i, err := strconv.Atoi(strings.TrimPrefix(name, "x"))
				if err != nil || i < 0 || i >= n {
					return nil, fmt.Errorf("highs: solution column %q", name)
				}
				s.X[i], _ = strconv.ParseFloat(val, 64)
			}
		}
	}
	if err := sc.Err(); err != nil {
		return nil, err
	}
	if !feasible {
		return s, fmt.Errorf("%w (%s)", ErrNoSolution, s.Status)
	}
	return s, nil
}

var (
	findOnce sync.Once
	found    string
	findErr  error
)

// Find locates the pinned binary: $HIGHS, then target/tools/highs-Version
// in the working directory or a parent, then highs on the PATH. It must
// report Version.
func Find() (string, error) {
	findOnce.Do(func() { found, findErr = find() })
	return found, findErr
}

func find() (string, error) {
	var cands []string
	if p := os.Getenv("HIGHS"); p != "" {
		cands = append(cands, p)
	} else {
		if wd, err := os.Getwd(); err == nil {
			for d := wd; ; d = filepath.Dir(d) {
				cands = append(cands, filepath.Join(d, "target", "tools", "highs-"+Version, "bin", "highs"))
				if filepath.Dir(d) == d {
					break
				}
			}
		}
		if p, err := exec.LookPath("highs"); err == nil {
			cands = append(cands, p)
		}
	}
	for _, p := range cands {
		if _, err := os.Stat(p); err != nil {
			continue
		}
		out, err := exec.Command(p, "--version").Output()
		if err != nil {
			continue
		}
		if !strings.Contains(string(out), "HiGHS version "+Version+" ") {
			return "", fmt.Errorf("highs: %s is not version %s; run hack/highs/install.sh", p, Version)
		}
		return p, nil
	}
	return "", fmt.Errorf("highs: no HiGHS %s; run hack/highs/install.sh", Version)
}
