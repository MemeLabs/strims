// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package jsonctl runs a fleet controller in another process. The process
// reads a Hello line, then an Observation line each step, and answers each
// observation with a Reply line, on its standard input and output.
package jsonctl

import (
	"bufio"
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"slices"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Hello is the first line the process reads.
type Hello struct {
	Type string `json:"type"`
	// Seed is the process's own seed; a run is deterministic only if the
	// process is, given its seed and its lines.
	Seed     uint64        `json:"seed"`
	Price    cloud.Money   `json:"price"`
	Interval time.Duration `json:"interval_ns"`
	// Cities name geo.City values, which places and oracle counts index.
	Cities []string `json:"cities"`
	// Offerings are every account's offers; observations list the
	// orderable ones by index.
	Offerings []*fleet.Offering `json:"offerings"`
	MaxSwarms int               `json:"max_swarms"`
	Oracle    bool              `json:"oracle"`
}

// Observation is a step's line.
type Observation struct {
	Type      string           `json:"type"`
	Now       time.Time        `json:"now"`
	Telemetry *fleet.Telemetry `json:"telemetry"`
	// Orderable index Hello.Offerings: offers orderable now within the
	// accounts' quotas.
	Orderable []int `json:"orderable"`
	// Nodes are each account's nodes.
	Nodes map[string][]*cloud.Node `json:"nodes"`
	// Errors are the last reply's failed actions.
	Errors []string `json:"errors,omitempty"`
	// Oracle is each live swarm's viewers by city at offsets from now, in
	// oracle runs.
	Oracle map[string]map[fleet.SwarmID][]int `json:"oracle,omitempty"`
}

// Reply is the process's answer to an observation.
type Reply struct {
	Actions []Action `json:"actions"`
}

// Action is one of create, delete, assign, unassign, route and unroute.
type Action struct {
	Op       string        `json:"op"`
	Account  string        `json:"account,omitempty"`
	Node     string        `json:"node,omitempty"`
	Name     string        `json:"name,omitempty"`
	Location string        `json:"location,omitempty"`
	Plan     string        `json:"plan,omitempty"`
	Term     string        `json:"term,omitempty"`
	Swarm    fleet.SwarmID `json:"swarm,omitempty"`
}

// OracleOffsets are the offsets an oracle observation counts viewers at.
var OracleOffsets = []time.Duration{0, 10 * time.Minute, 30 * time.Minute, time.Hour}

// Controller runs Command, split on spaces.
type Controller struct {
	Command string
	Every   time.Duration
	// StepTimeout bounds the wait for a reply.
	StepTimeout time.Duration

	cmd    *exec.Cmd
	in     *bufio.Writer
	inPipe io.WriteCloser
	out    *bufio.Scanner
	index  map[cloud.PlanAt]map[string]int
	all    []*fleet.Offering
	errs   []string
}

// New returns the adapter; Command must be set.
func New() *Controller {
	return &Controller{Every: time.Minute, StepTimeout: 5 * time.Minute}
}

func (c *Controller) Name() string            { return "jsonctl" }
func (c *Controller) Interval() time.Duration { return c.Every }

func (c *Controller) start(ctx context.Context, env fleet.Env) error {
	args := strings.Fields(c.Command)
	if len(args) == 0 {
		return errors.New("jsonctl: no Command")
	}
	c.cmd = exec.Command(args[0], args[1:]...)
	c.cmd.Stderr = os.Stderr
	var err error
	if c.inPipe, err = c.cmd.StdinPipe(); err != nil {
		return err
	}
	stdout, err := c.cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := c.cmd.Start(); err != nil {
		return fmt.Errorf("jsonctl: %w", err)
	}
	c.in = bufio.NewWriterSize(c.inPipe, 1<<20)
	c.out = bufio.NewScanner(stdout)
	c.out.Buffer(make([]byte, 1<<20), 64<<20)

	h := Hello{Type: "hello", Seed: env.Rand().Uint64(), Price: env.Price(), Interval: c.Every, MaxSwarms: fleet.MaxSwarms,
		Oracle: env.Oracle() != nil}
	for _, city := range geo.Cities {
		h.Cities = append(h.Cities, city.Name())
	}
	c.index = map[cloud.PlanAt]map[string]int{}
	for _, p := range env.Accounts().List {
		cat, err := p.Catalog(ctx)
		if err != nil {
			return err
		}
		for _, o := range fleet.CatalogOfferings(p.Name(), cat, env.Accounts().FX) {
			pa := cloud.PlanAt{Plan: o.Offer.Plan, Location: o.Offer.Location}
			if c.index[pa] == nil {
				c.index[pa] = map[string]int{}
			}
			c.index[pa][o.Account] = len(c.all)
			c.all = append(c.all, o)
		}
	}
	h.Offerings = c.all
	return c.send(h)
}

func (c *Controller) send(v any) error {
	b, err := json.Marshal(v)
	if err != nil {
		return err
	}
	c.in.Write(b)
	c.in.WriteByte('\n')
	return c.in.Flush()
}

func (c *Controller) Step(ctx context.Context, env fleet.Env) error {
	if c.cmd == nil {
		if err := c.start(ctx, env); err != nil {
			return err
		}
	}
	v, err := fleet.NewView(ctx, env)
	if err != nil {
		return err
	}
	o := Observation{Type: "step", Now: env.Now(), Telemetry: v.Telemetry, Nodes: map[string][]*cloud.Node{}, Errors: c.errs}
	for _, of := range v.Offerings {
		o.Orderable = append(o.Orderable, c.index[cloud.PlanAt{Plan: of.Offer.Plan, Location: of.Offer.Location}][of.Account])
	}
	slices.Sort(o.Orderable)
	for _, p := range env.Accounts().List {
		ns, err := p.List(ctx)
		if err != nil {
			return err
		}
		slices.SortFunc(ns, func(a, b *cloud.Node) int { return cmp.Compare(a.ID, b.ID) })
		o.Nodes[p.Name()] = ns
	}
	if or := env.Oracle(); or != nil {
		o.Oracle = map[string]map[fleet.SwarmID][]int{}
		for _, d := range OracleOffsets {
			o.Oracle[d.String()] = or.Viewers(env.Now().Add(d))
		}
	}
	if err := c.send(o); err != nil {
		return fmt.Errorf("jsonctl: %w", err)
	}
	line := make(chan error, 1)
	go func() {
		if !c.out.Scan() {
			line <- cmp.Or(c.out.Err(), io.ErrUnexpectedEOF)
			return
		}
		line <- nil
	}()
	select {
	case err := <-line:
		if err != nil {
			return fmt.Errorf("jsonctl: reading a reply: %w", err)
		}
	case <-time.After(c.StepTimeout):
		return fmt.Errorf("jsonctl: no reply in %s", c.StepTimeout)
	}
	var r Reply
	if err := json.Unmarshal(c.out.Bytes(), &r); err != nil {
		return fmt.Errorf("jsonctl: reply: %w", err)
	}
	c.errs = nil
	for _, a := range r.Actions {
		if err := c.do(ctx, env, a); err != nil {
			c.errs = append(c.errs, fmt.Sprintf("%s: %v", a.Op, err))
		}
	}
	return nil
}

func (c *Controller) do(ctx context.Context, env fleet.Env, a Action) error {
	relay := fleet.RelayID{Account: a.Account, Node: a.Node}
	p := env.Accounts().Get(a.Account)
	if p == nil && a.Op != "assign" && a.Op != "unassign" && a.Op != "route" && a.Op != "unroute" {
		return fmt.Errorf("no account %q", a.Account)
	}
	switch a.Op {
	case "create":
		_, err := p.Create(ctx, cloud.NodeSpec{Name: a.Name, Location: a.Location, Plan: a.Plan, Term: a.Term})
		return err
	case "delete":
		return p.Delete(ctx, a.Node)
	case "assign":
		return env.Swarms().Assign(ctx, a.Swarm, relay)
	case "unassign":
		return env.Swarms().Unassign(ctx, a.Swarm, relay)
	case "route", "unroute":
		return env.DNS().SetRouted(ctx, relay, a.Op == "route")
	}
	return fmt.Errorf("unknown op %q", a.Op)
}

// Close ends the process.
func (c *Controller) Close() error {
	if c.cmd == nil {
		return nil
	}
	c.inPipe.Close()
	return c.cmd.Wait()
}
