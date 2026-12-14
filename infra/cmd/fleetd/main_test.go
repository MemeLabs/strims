// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
)

const tofuKeys = `
env: dev
zone: relay.dev.example.com
zone_id: Z1
profile: strims-dev
password: secret
boot:
  user_data: "node-name: @NODE_NAME@\n"
  ssh_keys: [ssh-ed25519 AAAA op]
  labels: { strims-role: relay }
accounts:
  currency: EUR
  cloud:
    a: { driver: hetzner, api_token: t }
  dns:
    relay_zone: { driver: route53, key: k, secret: s }
`

func load(t *testing.T, text string) *Config {
	t.Helper()
	path := filepath.Join(t.TempDir(), "config.yaml")
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
	c, err := LoadConfig(path)
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func TestConfigDefaults(t *testing.T) {
	c := load(t, tofuKeys)
	want := Defaults()
	if c.Frozen != want.Frozen || c.Limits != want.Limits || c.Controller != want.Controller || c.Price != want.Price ||
		c.Home != want.Home || c.State != want.State || c.Kubeconfig != "" {
		t.Errorf("config %+v, want the defaults", c)
	}
	if c.Env != "dev" || c.ZoneID != "Z1" || c.Profile != "strims-dev" || c.Boot.UserData != "node-name: @NODE_NAME@\n" ||
		!reflect.DeepEqual(c.Boot.SSHKeys, []string{"ssh-ed25519 AAAA op"}) || c.Boot.Labels["strims-role"] != "relay" {
		t.Errorf("tofu's keys %+v", c)
	}
	if c.Accounts.Currency != "EUR" || len(c.Accounts.Cloud) != 1 {
		t.Errorf("accounts %+v", c.Accounts)
	}
	if _, ok := c.Accounts.DNS["relay_zone"]; !ok {
		t.Error("no dns.relay_zone")
	}
}

func TestConfigOverrides(t *testing.T) {
	c := load(t, tofuKeys+`
frozen: false
limits: { max_nodes: 10 }
set: [Gap=0.05]
someday: a key fleetd doesn't know
`)
	if c.Frozen {
		t.Error("frozen")
	}
	if want := (Limits{MaxNodes: 10, MaxCreates: 6, MaxDeletes: 6, MaxHourly: 1}); c.Limits != want {
		t.Errorf("limits %+v, want %+v", c.Limits, want)
	}
	if !reflect.DeepEqual(c.Set, []string{"Gap=0.05"}) {
		t.Errorf("set %q", c.Set)
	}
}

// stub is a world whose refreshes fail while errs lasts; any method it
// doesn't have panics.
type stub struct {
	reconcile.World
	errs []error
}

func (s *stub) Refresh(context.Context) error {
	if len(s.errs) == 0 {
		return nil
	}
	err := s.errs[0]
	s.errs = s.errs[1:]
	return err
}

func (s *stub) Now() time.Time              { return time.Date(2026, 12, 13, 0, 0, 0, 0, time.UTC) }
func (s *stub) Accounts() *cloud.Providers  { return &cloud.Providers{} }
func (s *stub) Telemetry() *fleet.Telemetry { return &fleet.Telemetry{} }
func (s *stub) Swarms() fleet.SwarmControl  { return nil }
func (s *stub) Oracle() fleet.Oracle        { return nil }

// counter counts its steps and saves them; it wants nothing.
type counter struct {
	Steps int `json:"steps"`
}

func (c *counter) Name() string            { return "counter" }
func (c *counter) Interval() time.Duration { return time.Minute }
func (c *counter) Step(context.Context, fleet.Env) (*fleet.Desired, error) {
	c.Steps++
	return nil, nil
}
func (c *counter) Save() ([]byte, error) { return json.Marshal(c) }
func (c *counter) Load(b []byte) error   { return json.Unmarshal(b, c) }

var quiet = slog.New(slog.NewTextHandler(io.Discard, nil))

func mkCounter() (fleet.Controller, error) { return &counter{}, nil }

func steps(d *daemon) int { return d.loop.Controller.(*counter).Steps }

func TestNoStepBeforeEverySourceIsRead(t *testing.T) {
	failed := errors.New("a source failed")
	w := &stub{errs: []error{failed, failed, nil, failed}}
	d, err := newDaemon(w, mkCounter, reconcile.Defaults(), "", quiet)
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	for i, want := range []int{0, 0, 1, 2, 3} {
		d.tick(ctx)
		if got := steps(d); got != want {
			t.Errorf("after refresh %d: %d steps, want %d", i+1, got, want)
		}
	}
}

func TestSavedState(t *testing.T) {
	dir := t.TempDir()
	ctx := context.Background()
	d, err := newDaemon(&stub{}, mkCounter, reconcile.Defaults(), dir, quiet)
	if err != nil {
		t.Fatal(err)
	}
	d.tick(ctx)
	d.tick(ctx)
	if d.state != filepath.Join(dir, "counter.json") {
		t.Errorf("state file %s", d.state)
	}
	again, err := newDaemon(&stub{}, mkCounter, reconcile.Defaults(), dir, quiet)
	if err != nil {
		t.Fatal(err)
	}
	if got := steps(again); got != 2 {
		t.Errorf("restarted with %d steps, want the 2 saved", got)
	}
	// Only the state file is left: each save renames its temporary file.
	if es, _ := os.ReadDir(dir); len(es) != 1 {
		t.Errorf("the state dir holds %d files, want 1", len(es))
	}

	if err := os.WriteFile(d.state, []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	fresh, err := newDaemon(&stub{}, mkCounter, reconcile.Defaults(), dir, quiet)
	if err != nil {
		t.Fatal(err)
	}
	if got := steps(fresh); got != 0 {
		t.Errorf("a bad state file left %d steps, want a fresh controller", got)
	}
}
