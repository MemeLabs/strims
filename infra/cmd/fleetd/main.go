// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Command fleetd runs a fleet controller over the real fleet: each
// interval it refreshes the fleet and steps the controller, and the
// reconciler moves the fleet to what the controller wants. It places
// viewers with DB-IP's IP to City Lite database (IP Geolocation by DB-IP,
// https://db-ip.com), kept in its state directory and refreshed daily.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"log/slog"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"

	"gopkg.in/yaml.v3"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	_ "github.com/MemeLabs/strims/infra/pkg/cloud/drivers"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geoip"
	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53"
	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/live"
)

// Config is fleetd's config file. infra/fleet's apply.sh writes it from
// tofu's outputs, the infra config's fleet.<env> section and its accounts.
type Config struct {
	Env      string `yaml:"env"`
	Zone     string `yaml:"zone"`
	ZoneID   string `yaml:"zone_id"`
	Profile  string `yaml:"profile"`
	Password string `yaml:"password"`
	Boot     struct {
		UserData string            `yaml:"user_data"`
		SSHKeys  []string          `yaml:"ssh_keys"`
		Labels   map[string]string `yaml:"labels"`
	} `yaml:"boot"`
	// Frozen logs the actions the reconciler would make instead of making
	// them.
	Frozen bool   `yaml:"frozen"`
	Limits Limits `yaml:"limits"`
	// Controller names the controller, and Set its "Field=value"
	// overrides.
	Controller string   `yaml:"controller"`
	Set        []string `yaml:"set"`
	// Price is what a bad viewer-minute costs, in the base currency.
	Price float64 `yaml:"price"`
	// UnmeasuredBitrateMbps is the bitrate of a swarm whose stream rate no
	// relay measures; 0 is live.SvcOptions' default.
	UnmeasuredBitrateMbps float64 `yaml:"unmeasured_bitrate_mbps"`
	// Home is the home's API URL.
	Home string `yaml:"home"`
	// Kubeconfig names the cluster; empty is the one fleetd runs in.
	Kubeconfig string `yaml:"kubeconfig"`
	// State is the directory the controller's saved state is kept in, and
	// the GeoIP database in its geoip directory.
	State string `yaml:"state"`
	// Accounts are the vendor accounts and dns.relay_zone's key.
	Accounts cloud.Config `yaml:"accounts"`
}

// Limits bound the reconciler; 0 is no bound.
type Limits struct {
	MaxNodes   int     `yaml:"max_nodes"`
	MaxCreates int     `yaml:"max_creates"`
	MaxDeletes int     `yaml:"max_deletes"`
	MaxHourly  float64 `yaml:"max_hourly"`
}

// Defaults are the settings a config file leaves unset.
func Defaults() Config {
	return Config{
		Frozen:     true,
		Limits:     Limits{MaxNodes: 6, MaxCreates: 6, MaxDeletes: 6, MaxHourly: 1},
		Controller: "milp",
		Price:      0.01,
		Home:       "ws://home.strims:8083/api",
		State:      "/var/lib/strims-fleetd",
	}
}

// LoadConfig reads a config file over Defaults.
func LoadConfig(path string) (*Config, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	c := Defaults()
	if err := yaml.Unmarshal(b, &c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &c, nil
}

// stepTimeout bounds a refresh and the step after it.
const stepTimeout = 10 * time.Minute

func main() {
	path := flag.String("config", "/etc/fleetd/config.yaml", "the config file")
	flag.Parse()
	log := slog.New(slog.NewJSONHandler(os.Stdout, nil))
	if err := run(*path, log); err != nil {
		log.Error("fleetd", "err", err)
		os.Exit(1)
	}
}

// geoipRefresh is how often fleetd looks for a new month's GeoIP
// database, and geoipTimeout bounds each look, its download included.
const (
	geoipRefresh = 24 * time.Hour
	geoipTimeout = 15 * time.Minute
)

func run(path string, log *slog.Logger) error {
	c, err := LoadConfig(path)
	if err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGTERM, os.Interrupt)
	defer stop()
	mk := func() (fleet.Controller, error) { return controllers.New(c.Controller, c.Set...) }
	if _, err := mk(); err != nil {
		return err
	}
	octx, cancel := context.WithTimeout(ctx, geoipTimeout)
	places, err := geoip.Open(octx, geoip.Options{Dir: filepath.Join(c.State, "geoip")})
	cancel()
	if err != nil {
		return err
	}
	defer places.Close()
	log.Info("geoip", "month", places.Month())
	d, err := open(c, mk, places, log)
	if err != nil {
		return err
	}
	log.Info("started", "env", c.Env, "zone", c.Zone, "controller", c.Controller, "frozen", c.Frozen)
	go func() {
		t := time.NewTicker(geoipRefresh)
		defer t.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-t.C:
			}
			rctx, cancel := context.WithTimeout(ctx, geoipTimeout)
			if err := places.Refresh(rctx); err != nil {
				log.Warn("geoip", "month", places.Month(), "err", err)
			}
			cancel()
		}
	}()
	d.run(ctx)
	return nil
}

// open is the daemon c describes, placing viewers with places.
func open(c *Config, mk func() (fleet.Controller, error), places live.Places, log *slog.Logger) (*daemon, error) {
	accounts, err := cloud.Open(&c.Accounts)
	if err != nil {
		return nil, err
	}
	entry, ok := c.Accounts.DNS["relay_zone"]
	if !ok {
		return nil, errors.New("the accounts have no dns.relay_zone")
	}
	api, err := route53.Open(&entry)
	if err != nil {
		return nil, err
	}
	cluster, err := kube.Open(c.Kubeconfig)
	if err != nil {
		return nil, err
	}
	svc, err := live.NewSvc(cluster, live.SvcOptions{
		Profile: c.Profile, Zone: c.Zone, Password: c.Password, Home: c.Home, Places: places, Log: log,
		UnmeasuredMbps: c.UnmeasuredBitrateMbps,
	})
	if err != nil {
		return nil, err
	}
	w, err := live.New(accounts, api, svc, live.Options{
		Env: c.Env, ZoneID: c.ZoneID, Zone: c.Zone,
		Price: cloud.Money{Amount: c.Price, Currency: accounts.FX.Base},
		Boot:  live.Boot{UserData: c.Boot.UserData, SSHKeys: c.Boot.SSHKeys, Labels: c.Boot.Labels},
	})
	if err != nil {
		return nil, err
	}
	rc := reconcile.Defaults()
	rc.DNSTTL = route53.DefaultTTL
	rc.MaxNodes, rc.MaxCreates, rc.MaxDeletes, rc.MaxHourly = c.Limits.MaxNodes, c.Limits.MaxCreates, c.Limits.MaxDeletes, c.Limits.MaxHourly
	rc.Frozen = c.Frozen
	return newDaemon(w, mk, rc, c.State, log)
}

// world is the fleet as fleetd steps it.
type world interface {
	reconcile.World
	// Refresh reads the fleet; a source that fails keeps its last reading.
	Refresh(ctx context.Context) error
}

// daemon steps a controller over a world.
type daemon struct {
	w    world
	loop *reconcile.Loop
	// state is the controller's saved state's file; empty when it saves
	// none.
	state string
	log   *slog.Logger
	// read is whether a refresh has read every source.
	read bool
}

// newDaemon is a controller mk makes, with the state saved in dir loaded,
// over w.
func newDaemon(w world, mk func() (fleet.Controller, error), rc reconcile.Config, dir string, log *slog.Logger) (*daemon, error) {
	c, err := mk()
	if err != nil {
		return nil, err
	}
	d := &daemon{w: w, log: log}
	if _, ok := c.(fleet.Persistent); ok && dir != "" {
		d.state = filepath.Join(dir, c.Name()+".json")
		b, err := os.ReadFile(d.state)
		if err == nil {
			err = c.(fleet.Persistent).Load(b)
		}
		switch {
		case err == nil:
			log.Info("loaded the saved state", "file", d.state)
		case errors.Is(err, fs.ErrNotExist):
		default:
			// What a controller saves is learned, so it starts afresh.
			log.Warn("the saved state isn't loaded; starting afresh", "file", d.state, "err", err)
			if c, err = mk(); err != nil {
				return nil, err
			}
		}
	}
	r := reconcile.New(rc)
	r.Log = d.action
	d.loop = &reconcile.Loop{Controller: c, Reconciler: r}
	return d, nil
}

// run steps until ctx ends.
func (d *daemon) run(ctx context.Context) {
	t := time.NewTicker(d.loop.Controller.Interval())
	defer t.Stop()
	for {
		d.tick(ctx)
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
	}
}

// tick refreshes the world and steps, once a refresh has read every
// source: until then the world lists no nodes, and a controller would buy
// a fleet it may have.
func (d *daemon) tick(ctx context.Context) {
	ctx, cancel := context.WithTimeout(ctx, stepTimeout)
	defer cancel()
	if err := d.w.Refresh(ctx); err != nil {
		d.log.Warn("refresh", "err", err)
		if !d.read {
			return
		}
	} else {
		d.read = true
	}
	if err := d.loop.Step(ctx, d.w); err != nil {
		d.log.Warn("step", "err", err)
	}
	t := d.w.Telemetry()
	var serving, routed int
	for _, r := range t.Relays {
		if r.Serving {
			serving++
		}
		if r.Routed {
			routed++
		}
	}
	d.log.Info("stepped", "relays", len(t.Relays), "serving", serving, "routed", routed, "swarms", len(t.Swarms),
		"strays", len(t.Strays), "leftovers", len(t.Leftovers), "failed_steps", d.loop.FailedSteps)
	if err := d.save(); err != nil {
		d.log.Warn("saving the state", "file", d.state, "err", err)
	}
}

// save writes the controller's state, replacing the file whole.
func (d *daemon) save() error {
	if d.state == "" {
		return nil
	}
	b, err := d.loop.Controller.(fleet.Persistent).Save()
	if err != nil {
		return err
	}
	dir := filepath.Dir(d.state)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	f, err := os.CreateTemp(dir, ".state-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err := f.Write(b); err != nil {
		f.Close()
		return err
	}
	if err := f.Sync(); err != nil {
		f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	return os.Rename(f.Name(), d.state)
}

// action logs a reconciler's action, made or held.
func (d *daemon) action(a reconcile.Action) {
	attrs := []any{"kind", string(a.Kind)}
	if a.Relay != (fleet.RelayID{}) {
		attrs = append(attrs, "relay", a.Relay.Account+"/"+a.Relay.Node)
	}
	if a.Swarm != "" {
		attrs = append(attrs, "swarm", string(a.Swarm))
	}
	if b := a.Buy; b != nil {
		attrs = append(attrs, "account", b.Account, "name", b.Spec.Name, "plan", b.Spec.Plan, "location", b.Spec.Location)
	}
	if a.Leftover != nil {
		attrs = append(attrs, "leftover", a.Leftover.Name)
	}
	if a.Held != "" {
		attrs = append(attrs, "held", a.Held)
	}
	level := slog.LevelInfo
	if a.Err != nil {
		level = slog.LevelWarn
		attrs = append(attrs, "err", a.Err.Error())
	}
	d.log.Log(context.Background(), level, "action", attrs...)
}
