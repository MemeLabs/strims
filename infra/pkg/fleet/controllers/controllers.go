// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package controllers names the fleet controllers a run can pick.
package controllers

import (
	"fmt"
	"maps"
	"slices"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/reactive"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/static"
)

var registry = map[string]func() fleet.Controller{
	"static":   func() fleet.Controller { return static.New() },
	"reactive": func() fleet.Controller { return reactive.New() },
}

// Names lists the controllers.
func Names() []string { return slices.Sorted(maps.Keys(registry)) }

// New returns a fresh controller by name.
func New(name string) (fleet.Controller, error) {
	mk, ok := registry[name]
	if !ok {
		return nil, fmt.Errorf("no controller %q; have %v", name, Names())
	}
	return mk(), nil
}
