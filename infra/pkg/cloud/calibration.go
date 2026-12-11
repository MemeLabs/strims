// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	_ "embed"
	"time"
)

// Measurement is what was measured on one vendor's plan; 0 is unmeasured.
type Measurement struct {
	EgressMbps      float64       `yaml:"egress_mbps"`
	EgressKpps      float64       `yaml:"egress_kpps"`
	RelayMbpsPerCPU float64       `yaml:"relay_mbps_per_cpu"`
	LeadTimeP50     time.Duration `yaml:"lead_time_p50"`
	LeadTimeP95     time.Duration `yaml:"lead_time_p95"`
}

// Calibration is measurements by vendor and plan.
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

func (c *calibrated) Catalog(ctx context.Context) (*Catalog, error) {
	cat, err := c.Provider.Catalog(ctx)
	if err != nil {
		return nil, err
	}
	for i := range cat.Plans {
		m, ok := c.plans[cat.Plans[i].ID]
		if ok && (m.EgressMbps != 0 || m.EgressKpps != 0 || m.RelayMbpsPerCPU != 0) {
			cat.Plans[i].Capacity = &Capacity{
				EgressMbps:      m.EgressMbps,
				EgressKpps:      m.EgressKpps,
				RelayMbpsPerCPU: m.RelayMbpsPerCPU,
			}
		}
	}
	for i := range cat.Offers {
		if m, ok := c.plans[cat.Offers[i].Plan]; ok {
			cat.Offers[i].LeadTime.P50 = m.LeadTimeP50
			cat.Offers[i].LeadTime.P95 = m.LeadTimeP95
		}
	}
	return cat, nil
}
