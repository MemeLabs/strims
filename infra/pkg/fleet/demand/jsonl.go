// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package demand

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

type header struct {
	Start   time.Time     `json:"start"`
	Tick    time.Duration `json:"tick"`
	Ticks   int           `json:"ticks"`
	Streams []jsonStream  `json:"streams"`
}

type jsonStream struct {
	ID          int     `json:"id"`
	Channel     int     `json:"channel"`
	Home        string  `json:"home"`
	Ingress     string  `json:"ingress"`
	SeedUpMbps  float64 `json:"seed_up_mbps"`
	BitrateMbps float64 `json:"bitrate_mbps"`
	PeakViewers float64 `json:"peak_viewers"`
	Start       int     `json:"start"`
	End         int     `json:"end"`
}

// jsonCount is [stream, city, access, client, n].
type jsonCount [5]any

type jsonStep struct {
	Tick   int         `json:"tick"`
	Joins  []jsonCount `json:"joins,omitempty"`
	Leaves []jsonCount `json:"leaves,omitempty"`
}

// WriteJSONL writes t as a header line and a line per tick with changes.
func (t *Trace) WriteJSONL(w io.Writer) error {
	bw := bufio.NewWriter(w)
	e := json.NewEncoder(bw)
	h := header{Start: t.Start, Tick: t.Tick, Ticks: t.Ticks()}
	for _, s := range t.Streams {
		h.Streams = append(h.Streams, jsonStream{s.ID, s.Channel, s.Home.Name(), s.Ingress.String(), s.SeedUpMbps, s.BitrateMbps, s.PeakViewers, s.Start, s.End})
	}
	if err := e.Encode(h); err != nil {
		return err
	}
	counts := func(cs []Count) []jsonCount {
		var out []jsonCount
		for _, c := range cs {
			out = append(out, jsonCount{c.Stream, c.City.Name(), c.Class.Access.Name(), c.Class.Client.String(), c.N})
		}
		return out
	}
	for k, s := range t.Steps {
		if len(s.Joins)+len(s.Leaves) == 0 {
			continue
		}
		if err := e.Encode(jsonStep{Tick: k, Joins: counts(s.Joins), Leaves: counts(s.Leaves)}); err != nil {
			return err
		}
	}
	return bw.Flush()
}

// ReadJSONL reads a trace WriteJSONL wrote.
func ReadJSONL(r io.Reader) (*Trace, error) {
	d := json.NewDecoder(r)
	d.DisallowUnknownFields()
	var h header
	if err := d.Decode(&h); err != nil {
		return nil, fmt.Errorf("demand: trace header: %w", err)
	}
	t := &Trace{Start: h.Start, Tick: h.Tick, Steps: make([]Step, h.Ticks+1)}
	for _, s := range h.Streams {
		home, ok := geo.CityNamed(s.Home)
		if !ok {
			return nil, fmt.Errorf("demand: stream %d home %q", s.ID, s.Home)
		}
		in := HomeSeed
		if s.Ingress == CloudIngress.String() {
			in = CloudIngress
		}
		t.Streams = append(t.Streams, Stream{s.ID, s.Channel, home, in, s.SeedUpMbps, s.BitrateMbps, s.PeakViewers, s.Start, s.End})
	}
	counts := func(js []jsonCount) ([]Count, error) {
		var out []Count
		for _, j := range js {
			stream, sok := j[0].(float64)
			city, cok := geo.CityNamed(fmt.Sprint(j[1]))
			access, aok := accessNamed(fmt.Sprint(j[2]))
			n, nok := j[4].(float64)
			if !sok || !cok || !aok || !nok || int(stream) < 0 || int(stream) >= len(t.Streams) {
				return nil, fmt.Errorf("demand: count %v", j)
			}
			client := Browser
			if j[3] == Native.String() {
				client = Native
			}
			out = append(out, Count{Cohort{int(stream), city, Class{access, client}}, int(n)})
		}
		return out, nil
	}
	for d.More() {
		var s jsonStep
		if err := d.Decode(&s); err != nil {
			return nil, fmt.Errorf("demand: trace: %w", err)
		}
		if s.Tick < 0 || s.Tick >= len(t.Steps) {
			return nil, fmt.Errorf("demand: tick %d", s.Tick)
		}
		var err error
		if t.Steps[s.Tick].Joins, err = counts(s.Joins); err != nil {
			return nil, err
		}
		if t.Steps[s.Tick].Leaves, err = counts(s.Leaves); err != nil {
			return nil, err
		}
	}
	return t, nil
}

func accessNamed(name string) (geo.Access, bool) {
	for _, a := range geo.Accesses {
		if a.Name() == name {
			return a, true
		}
	}
	return 0, false
}
