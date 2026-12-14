// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"sync"

	"gopkg.in/yaml.v3"
)

// Config is the infra config file.
type Config struct {
	// Currency is the base currency FX converts to; empty is USD.
	Currency string               `yaml:"currency"`
	FX       map[string]float64   `yaml:"fx"`
	Cloud    map[string]yaml.Node `yaml:"cloud"`
	// DNS is the DNS accounts, by role; infra/fleet's scripts read them.
	DNS map[string]yaml.Node `yaml:"dns"`
	// Fleet is the fleet controller's settings by env, which infra/fleet's
	// scripts put in its config (infra/cmd/fleetd).
	Fleet map[string]yaml.Node `yaml:"fleet"`
}

// Common is the part of a provider entry every driver takes.
type Common struct {
	Driver string `yaml:"driver"`
	// Quotas are account-wide limits the vendor's API doesn't report.
	Quotas map[Resource]int64 `yaml:"quotas"`
}

// Driver opens a provider from its config entry.
type Driver func(name string, entry *yaml.Node) (Provider, error)

var (
	driversMu sync.Mutex
	drivers   = map[string]Driver{}
)

// Register makes a driver available to Open under the entry's driver key.
func Register(driver string, d Driver) {
	driversMu.Lock()
	defer driversMu.Unlock()
	if _, ok := drivers[driver]; ok {
		panic("cloud: driver registered twice: " + driver)
	}
	drivers[driver] = d
}

// ConfigPath is $STRIMS_INFRA_CONFIG, or ~/.strims/infra.yaml.
func ConfigPath() string {
	if p := os.Getenv("STRIMS_INFRA_CONFIG"); p != "" {
		return p
	}
	home, _ := os.UserHomeDir()
	return filepath.Join(home, ".strims", "infra.yaml")
}

// LoadConfig reads a config file, refusing unknown keys.
func LoadConfig(path string) (*Config, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var c Config
	if err := decodeStrict(b, &c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &c, nil
}

// DecodeEntry decodes a provider entry into v, refusing unknown keys.
func DecodeEntry(entry *yaml.Node, v any) error {
	b, err := yaml.Marshal(entry)
	if err != nil {
		return err
	}
	return decodeStrict(b, v)
}

func decodeStrict(b []byte, v any) error {
	d := yaml.NewDecoder(bytes.NewReader(b))
	d.KnownFields(true)
	return d.Decode(v)
}

// Open opens every cloud provider in c, with calibration joined and market
// data cached.
func Open(c *Config) (*Providers, error) {
	ps := &Providers{FX: FX{Base: c.Currency, Rates: c.FX}}
	if ps.FX.Base == "" {
		ps.FX.Base = "USD"
	}
	names := make([]string, 0, len(c.Cloud))
	for name := range c.Cloud {
		names = append(names, name)
	}
	sort.Strings(names)
	for _, name := range names {
		entry := c.Cloud[name]
		var common struct {
			Driver string `yaml:"driver"`
		}
		if err := entry.Decode(&common); err != nil {
			return nil, fmt.Errorf("provider %s: %w", name, err)
		}
		driversMu.Lock()
		d, ok := drivers[common.Driver]
		driversMu.Unlock()
		if !ok {
			return nil, fmt.Errorf("provider %s: unknown driver %q", name, common.Driver)
		}
		p, err := d(name, &entry)
		if err != nil {
			return nil, fmt.Errorf("provider %s: %w", name, err)
		}
		ps.List = append(ps.List, Cached(Calibrated(p, DefaultCalibration), DefaultTTLs))
	}
	return ps, nil
}
