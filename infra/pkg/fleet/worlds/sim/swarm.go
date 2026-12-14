// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"cmp"
	"math"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// flow is a stream's tick in the delivery model.
type flow struct {
	st       *stream
	r        float64
	n        []float64
	nAll     float64
	stranded float64
	demand   []float64
	p2p      []float64
	deficit  []float64
	upload   float64
	down     bool
	relays   []*node
	// holders are the ingress relay, if any, then the other relays.
	holders []*node
}

// mesh is what each relay forwards to the stream's other relays when phi
// of the stream reaches them.
func (f *flow) mesh(phi float64) float64 {
	H := float64(len(f.relays))
	if H < 2 {
		return 0
	}
	return f.r * phi * (H - 1) / H
}

// source is an uploader of a stream's data beyond its viewers.
type source struct {
	relay *node
	place geo.Place
	avail float64
	// spare is capacity beyond avail the stream could have had.
	spare float64
	used  float64
	// gives is the effective rate it supplies each city.
	gives []float64
}

// serve runs the delivery model for every live stream at this tick: what
// each city's viewers receive from their peers, the seed and the relays,
// whose capacity the streams on them share.
func (s *Sim) serve() {
	streams := s.liveStreams()
	flows := make([]*flow, len(streams))
	for i, st := range streams {
		flows[i] = s.flowOf(st)
	}
	alloc, spares := s.allocate(flows)
	egress := map[*node]float64{}
	for i, f := range flows {
		for n, used := range s.deliver(f, alloc[i], spares[i]) {
			egress[n] += used
		}
	}
	secs := s.tick.Seconds()
	for _, a := range s.accounts {
		for _, n := range a.live() {
			n.egressMbps = egress[n]
			if n.egressMbps > 0 {
				a.bill.Egress(n.n.ID, uint64(n.egressMbps*1e6/8*secs), s.now)
			}
			if n.serving() {
				s.m.relayHours += s.tick.Hours()
				s.m.utilHours += s.tick.Hours() * n.egressMbps / n.capMbps
			}
		}
	}
}

// allocate splits what each relay uploads at most among the flows on it,
// max-min fair: what each flow gets of each relay, and its share of what
// the relay has left.
func (s *Sim) allocate(flows []*flow) (alloc, spares []map[*node]float64) {
	type request struct {
		flow int
		need float64
	}
	requests := map[*node][]request{}
	var relays []*node
	for i, f := range flows {
		if f.down || f.nAll == 0 {
			continue
		}
		H := float64(len(f.relays))
		for j, need := range s.partition(f) {
			h := f.holders[j]
			if h == f.st.ingress {
				need = max(f.r, need+f.r*min(1, H))
			} else {
				need += f.mesh(1)
			}
			if _, ok := requests[h]; !ok {
				relays = append(relays, h)
			}
			requests[h] = append(requests[h], request{i, need})
		}
	}
	alloc = make([]map[*node]float64, len(flows))
	spares = make([]map[*node]float64, len(flows))
	for i := range alloc {
		alloc[i], spares[i] = map[*node]float64{}, map[*node]float64{}
	}
	for _, n := range relays {
		if n.gone() {
			continue
		}
		rs := requests[n]
		needs := make([]float64, len(rs))
		for j, r := range rs {
			needs[j] = r.need
		}
		up := n.capMbps * s.sc.Swarm.RelayUse
		got := waterfill(up, needs)
		spare := up
		for _, g := range got {
			spare -= g
		}
		for j, g := range got {
			alloc[rs[j].flow][n] = g
			spares[rs[j].flow][n] = max(0, spare) / float64(len(rs))
		}
	}
	return alloc, spares
}

// flowOf is a stream's viewers, demand and peer supply by city.
func (s *Sim) flowOf(st *stream) *flow {
	sw := s.sc.Swarm
	f := newFlow(st)
	up := make([]float64, len(geo.Cities))
	for _, k := range sortedKeys(st.viewers) {
		v := float64(st.viewers[k])
		if k.boot == (fleet.RelayID{}) {
			f.stranded += v
			continue
		}
		share := sw.ViewerUpload.Browser
		if k.class.Client == demand.Native {
			share = sw.ViewerUpload.Native
		}
		f.n[k.city] += v
		u := v * min(k.class.Access.UpMbps()*sw.UplinkUse, share*f.r)
		up[k.city] += u
		f.upload += u
	}
	s.peers(f, up)
	return f
}

func newFlow(st *stream) *flow {
	return &flow{st: st, r: st.d.BitrateMbps, n: make([]float64, len(geo.Cities)), demand: make([]float64, len(geo.Cities)),
		p2p: make([]float64, len(geo.Cities)), deficit: make([]float64, len(geo.Cities))}
}

// peers sets f's demand, what its viewers supply each other and the
// deficits by city, from its viewers and their upload by city, and its
// holders.
func (s *Sim) peers(f *flow, up []float64) {
	st := f.st
	var total float64
	for _, c := range geo.Cities {
		f.nAll += f.n[c]
		f.demand[c] = f.n[c] * f.r
		total += f.demand[c]
	}
	for _, c := range geo.Cities {
		if f.demand[c] == 0 {
			continue
		}
		var p float64
		for _, o := range geo.Cities {
			p += up[o] * f.demand[c] / total * s.eta[o][c]
		}
		f.p2p[c] = min(p*(f.nAll-1)/f.nAll, f.demand[c])
		f.deficit[c] = f.demand[c] - f.p2p[c]
	}
	f.down = st.d.Ingress == demand.CloudIngress && (st.ingress == nil || !st.ingress.serving())
	f.holders = s.holders(st)
	for _, h := range f.holders {
		if h != st.ingress {
			f.relays = append(f.relays, h)
		}
	}
}

// partition is the upload each holder needs for the deficits of the cities
// it is the nearest holder to.
func (s *Sim) partition(f *flow) []float64 {
	parts := make([]float64, len(f.holders))
	for _, c := range geo.Cities {
		if f.deficit[c] <= 0 {
			continue
		}
		best, eta := -1, 0.0
		for j, h := range f.holders {
			if e := s.etaFrom(h.place, c); e > eta {
				best, eta = j, e
			}
		}
		if best >= 0 {
			parts[best] += f.deficit[c] / eta
		}
	}
	return parts
}

// waterfill splits capacity among needs, max-min fair.
func waterfill(capacity float64, needs []float64) []float64 {
	got := make([]float64, len(needs))
	order := make([]int, len(needs))
	for i := range order {
		order[i] = i
	}
	slices.SortStableFunc(order, func(a, b int) int { return cmp.Compare(needs[a], needs[b]) })
	left := capacity
	for j, i := range order {
		got[i] = min(needs[i], left/float64(len(order)-j))
		left -= got[i]
	}
	return got
}

func (s *Sim) etaFrom(p geo.Place, c geo.City) float64 {
	return s.etaOf(p.RTT(geo.At(c)) + viewerLastMile)
}

// need is the upload a source at p sends to fill deficits by city.
func (s *Sim) need(f *flow, deficit []float64, p geo.Place) float64 {
	var n float64
	for _, c := range geo.Cities {
		if deficit[c] > 0 {
			n += deficit[c] / s.etaFrom(p, c)
		}
	}
	return n
}

// deliver supplies a stream's cities from its seed and relays and scores
// its tick; spare is each relay's capacity left beyond its allocations, as
// the stream's share. It returns what each relay sent.
func (s *Sim) deliver(f *flow, alloc, spare map[*node]float64) map[*node]float64 {
	sw := s.sc.Swarm
	st := f.st
	tickMin := s.tick.Minutes()
	sent := map[*node]float64{}
	var b Bad
	b.Startup, st.startup = st.startup, 0
	defer func() {
		// A viewer's minute is bad at most once.
		if lim := (f.nAll + f.stranded) * tickMin; b.Total() > lim {
			b = b.scaled(lim / b.Total())
		}
		s.m.bad.add(b)
		s.writeSwarm(f, b)
	}()

	s.m.viewerMinutes += (f.nAll + f.stranded) * tickMin
	b.Stranded += f.stranded * tickMin
	if f.nAll == 0 || f.down {
		if f.down {
			b.Outage += f.nAll * tickMin
			st.delivered = 0
		}
		st.supplied, st.sent = nil, nil
		return sent
	}

	sp := s.source(f, alloc, spare)
	seed, sources := sp.seed, sp.sources
	supplied := map[fleet.RelayID]float64{}
	st.sent = map[fleet.RelayID]float64{}
	for _, src := range sources {
		if src.relay == nil {
			continue
		}
		sent[src.relay] += src.used
		st.sent[src.relay.id()] += src.used
		var eff float64
		for _, g := range src.gives {
			eff += g
		}
		supplied[src.relay.id()] = eff / sp.total
	}
	for _, id := range sortedRelays(st.supplied) {
		if _, ok := supplied[id]; !ok {
			re := sw.Reconnect
			if n := s.node(id); n == nil || !n.serving() {
				re = sw.ReconnectAbrupt
			}
			b.Churn += st.supplied[id] * f.nAll * re.Minutes()
		}
	}
	st.supplied = supplied

	stall := sw.stallShare(sp.slack)
	var delivered float64
	fan := max(1, f.upload/(f.nAll*f.r))
	hops := min(10, max(1, math.Log(1+f.nAll/(1+float64(len(f.relays))))/math.Log(1+fan)))
	for _, c := range geo.Cities {
		if f.n[c] == 0 {
			continue
		}
		got := sp.got(f, c)
		delivered += got * f.n[c]
		if sw.short(got) {
			b.Shortfall += f.n[c] * tickMin
		} else {
			b.Stall += f.n[c] * tickMin * stall
		}
		direct := seed.place.RTT(geo.At(c))/2 + sw.Chunk
		lag := f.p2p[c] * float64(direct+time.Duration(hops*float64(s.vvRTT(f)/2+sw.Chunk)))
		w := f.p2p[c]
		for _, src := range sources {
			if src.gives == nil || src.gives[c] == 0 {
				continue
			}
			l := src.place.RTT(geo.At(c))/2 + sw.Chunk
			if src.relay != nil && src != seed {
				l += seed.place.RTT(src.place)/2 + sw.Chunk
			}
			lag += src.gives[c] * float64(l)
			w += src.gives[c]
		}
		if w > 0 {
			s.m.lag.add(time.Duration(lag/w).Seconds(), f.n[c])
		}
	}
	st.delivered = delivered / f.nAll
	return sent
}

// sourcing is what a stream's seed and relays supply it at a tick.
type sourcing struct {
	seed *source
	// sources are the seed, then the relays.
	sources []*source
	// alpha is the share of the stream the seed has to send.
	alpha float64
	// deficit is each city's demand left unmet.
	deficit []float64
	total   float64
	// slack is the supply the stream could have had over its demand.
	slack float64
}

// got is the share of the stream city c's viewers receive.
func (sp *sourcing) got(f *flow, c geo.City) float64 {
	return min(sp.alpha, (f.demand[c]-sp.deficit[c])/f.demand[c])
}

// source fills a stream's deficits from its seed and relays; spare is each
// relay's capacity left beyond its allocations, as the stream's share.
func (s *Sim) source(f *flow, alloc, spare map[*node]float64) sourcing {
	sw := s.sc.Swarm
	st := f.st
	seed := &source{place: geo.At(st.d.Home), avail: st.d.SeedUpMbps * sw.UplinkUse}
	if st.ingress != nil {
		seed = &source{relay: st.ingress, place: st.ingress.place, avail: alloc[st.ingress], spare: spare[st.ingress]}
	}
	// The seed sends one copy into the relays, which pass it among
	// themselves; no one has more of the stream than the seed sent.
	alpha := min(1, seed.avail/f.r)
	phi := 1.0
	if len(f.relays) > 0 {
		feed := min(seed.avail, f.r)
		phi = feed / f.r
		seed.avail -= feed
		seed.used += feed
	}
	sources := []*source{seed}
	for _, h := range f.relays {
		mesh := min(alloc[h], f.mesh(phi))
		sources = append(sources, &source{relay: h, place: h.place, avail: alloc[h] - mesh, spare: spare[h], used: mesh})
	}
	var total float64
	for _, d := range f.demand {
		total += d
	}
	meanEta := func(src *source) float64 {
		var e float64
		for _, c := range geo.Cities {
			e += f.demand[c] / total * s.etaFrom(src.place, c)
		}
		return e
	}
	benefit := make([]float64, len(sources))
	for i, src := range sources {
		for _, c := range geo.Cities {
			benefit[i] += f.deficit[c] * s.etaFrom(src.place, c)
		}
	}
	order := make([]int, len(sources))
	for i := range order {
		order[i] = i
	}
	slices.SortStableFunc(order, func(a, b int) int { return cmp.Compare(benefit[b], benefit[a]) })

	deficit := slices.Clone(f.deficit)
	potential := 0.0
	for _, p := range f.p2p {
		potential += p
	}
	for _, src := range sources {
		src.gives = make([]float64, len(geo.Cities))
		potential += (src.avail + src.spare) * meanEta(src)
	}
	// Sources fill deficits from their allocations, then from what their
	// relays have spare.
	for _, pass := range [2]func(*source) *float64{
		func(src *source) *float64 { return &src.avail },
		func(src *source) *float64 { return &src.spare },
	} {
		for _, i := range order {
			src := sources[i]
			avail := pass(src)
			need := s.need(f, deficit, src.place)
			if need == 0 || *avail <= 0 {
				continue
			}
			share := min(1, *avail/need)
			for _, c := range geo.Cities {
				if deficit[c] <= 0 {
					continue
				}
				eff := deficit[c] * share
				deficit[c] -= eff
				src.gives[c] += eff
				used := eff / s.etaFrom(src.place, c)
				src.used += used
				*avail -= used
			}
		}
	}
	return sourcing{seed: seed, sources: sources, alpha: alpha, deficit: deficit, total: total, slack: potential / total}
}

// stallShare is the share of minutes stalled at a slack, the supply a
// stream could have had over its demand.
func (sw *Swarm) stallShare(slack float64) float64 {
	s := logistic(slack, sw.Stall.Knee, sw.Stall.Width)
	if t := sw.Stall.Tail; t.Share > 0 {
		s = (1-t.Share)*s + t.Share*logistic(slack, t.Knee, t.Width)
	}
	return s
}

// logistic falls through 1/2 at x = knee with width.
func logistic(x, knee, width float64) float64 {
	return 1 / (1 + math.Exp((x-knee)/width))
}

// short is whether a viewer receiving got of the stream misses too much of
// it for its minutes to count as anything but bad.
func (sw *Swarm) short(got float64) bool {
	return got < 1-sw.Shortfall
}

// vvRTT is the mean round trip between two of a stream's viewers.
func (s *Sim) vvRTT(f *flow) time.Duration {
	var rtt, w float64
	for _, a := range geo.Cities {
		for _, b := range geo.Cities {
			if f.n[a] > 0 && f.n[b] > 0 {
				x := f.n[a] * f.n[b]
				rtt += x * float64(a.RTT(b)+2*viewerLastMile)
				w += x
			}
		}
	}
	if w == 0 {
		return 0
	}
	return time.Duration(rtt / w)
}
