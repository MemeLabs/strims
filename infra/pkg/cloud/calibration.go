// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	_ "embed"
	"fmt"
	"path"
	"time"
)

// Measurement is what is known of a vendor's plan beyond its catalog; 0 is
// unknown.
type Measurement struct {
	EgressMbps  float64       `yaml:"egress_mbps"`
	LeadTimeP50 time.Duration `yaml:"lead_time_p50"`
	LeadTimeP95 time.Duration `yaml:"lead_time_p95"`
}

// Calibration is measurements by vendor and plan ID or path.Match pattern;
// an ID beats a pattern.
type Calibration map[Vendor]map[string]Measurement

//go:embed calibration.yaml
var calibrationYAML []byte

// DefaultCalibration is calibration.yaml.
var DefaultCalibration = func() Calibration {
	var c Calibration
	if err := decodeStrict(calibrationYAML, &c); err != nil {
		panic("cloud: calibration.yaml: " + err.Error())
	}
	return c
}()

// Calibrated wraps p so its catalog carries cal's measurements.
func Calibrated(p Provider, cal Calibration) Provider {
	return &calibrated{Provider: p, plans: cal[p.Vendor()]}
}

type calibrated struct {
	Provider
	plans map[string]Measurement
}

// lookup is plan's measurement.
func (c *calibrated) lookup(plan string) (Measurement, bool, error) {
	if m, ok := c.plans[plan]; ok {
		return m, true, nil
	}
	var m Measurement
	found := ""
	for pat, pm := range c.plans {
		ok, err := path.Match(pat, plan)
		if err != nil {
			return Measurement{}, false, fmt.Errorf("calibration pattern %q: %w", pat, err)
		}
		if !ok {
			continue
		}
		if found != "" {
			return Measurement{}, false, fmt.Errorf("plan %s matches calibration patterns %q and %q", plan, found, pat)
		}
		m, found = pm, pat
	}
	return m, found != "", nil
}

func (c *calibrated) Catalog(ctx context.Context) (*Catalog, error) {
	cat, err := c.Provider.Catalog(ctx)
	if err != nil {
		return nil, err
	}
	for i := range cat.Plans {
		m, ok, err := c.lookup(cat.Plans[i].ID)
		if err != nil {
			return nil, err
		}
		if ok && m.EgressMbps != 0 {
			cat.Plans[i].EgressMbps = m.EgressMbps
		}
	}
	for i := range cat.Offers {
		m, ok, err := c.lookup(cat.Offers[i].Plan)
		if err != nil {
			return nil, err
		}
		if ok && (m.LeadTimeP50 != 0 || m.LeadTimeP95 != 0) {
			cat.Offers[i].LeadTime.P50 = m.LeadTimeP50
			cat.Offers[i].LeadTime.P95 = m.LeadTimeP95
		}
	}
	return cat, nil
}
