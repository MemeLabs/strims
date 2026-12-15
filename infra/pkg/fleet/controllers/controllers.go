// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package controllers names the fleet controllers a run can pick.
package controllers

import (
	"fmt"
	"maps"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/milp"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/reactive"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/static"
)

var registry = map[string]func() fleet.Controller{
	"static":   func() fleet.Controller { return static.New() },
	"reactive": func() fleet.Controller { return reactive.New() },
	"milp":     func() fleet.Controller { return milp.New() },
}

// Names lists the controllers.
func Names() []string { return slices.Sorted(maps.Keys(registry)) }

// New returns a fresh controller by name, or by "name/label" for an arm of
// it, with exported fields set from "Field=value" overrides.
func New(name string, set ...string) (fleet.Controller, error) {
	base, _, _ := strings.Cut(name, "/")
	mk, ok := registry[base]
	if !ok {
		return nil, fmt.Errorf("no controller %q; have %v", name, Names())
	}
	c := mk()
	for _, kv := range set {
		if err := Set(c, kv); err != nil {
			return nil, fmt.Errorf("%s: %w", name, err)
		}
	}
	return c, nil
}

// Set sets an exported field of the struct x points to from "Field=value":
// a duration, float, int, bool, string or comma list.
func Set(x any, kv string) error {
	k, val, ok := strings.Cut(kv, "=")
	if !ok {
		return fmt.Errorf("override %q is not Field=value", kv)
	}
	v := reflect.ValueOf(x)
	if v.Kind() != reflect.Pointer || v.Elem().Kind() != reflect.Struct {
		return fmt.Errorf("no fields to set")
	}
	f := v.Elem().FieldByName(k)
	if !f.IsValid() || !f.CanSet() {
		return fmt.Errorf("no field %s", k)
	}
	var err error
	switch {
	case f.Type() == reflect.TypeFor[time.Duration]():
		var d time.Duration
		d, err = time.ParseDuration(val)
		f.SetInt(int64(d))
	case f.Kind() == reflect.Float64:
		var x float64
		x, err = strconv.ParseFloat(val, 64)
		f.SetFloat(x)
	case f.Kind() == reflect.Bool:
		var b bool
		b, err = strconv.ParseBool(val)
		f.SetBool(b)
	case f.Kind() == reflect.Int:
		var x int64
		x, err = strconv.ParseInt(val, 10, 64)
		f.SetInt(x)
	case f.Kind() == reflect.String:
		f.SetString(val)
	case f.Kind() == reflect.Slice && f.Type().Elem().Kind() == reflect.String:
		f.Set(reflect.ValueOf(strings.Split(val, ",")))
	default:
		return fmt.Errorf("field %s: can't set a %s", k, f.Type())
	}
	if err != nil {
		return fmt.Errorf("field %s: %w", k, err)
	}
	return nil
}
