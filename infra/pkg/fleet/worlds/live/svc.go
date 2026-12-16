// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package live

import (
	"bytes"
	"cmp"
	"context"
	"crypto/sha256"
	"encoding/base32"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"maps"
	"net/netip"
	"net/url"
	"slices"
	"strings"
	"sync"
	"time"

	"google.golang.org/protobuf/proto"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
	"github.com/MemeLabs/strims/infra/pkg/svcapi"
	"github.com/MemeLabs/strims/pkg/apis"
	authv1 "github.com/MemeLabs/strims/pkg/apis/auth/v1"
	authv1errors "github.com/MemeLabs/strims/pkg/apis/auth/v1/errors"
	autoseedv1 "github.com/MemeLabs/strims/pkg/apis/autoseed/v1"
	daov1errors "github.com/MemeLabs/strims/pkg/apis/dao/v1/errors"
	metricsv1 "github.com/MemeLabs/strims/pkg/apis/metrics/v1"
	networkv1 "github.com/MemeLabs/strims/pkg/apis/network/v1"
	networkv1bootstrap "github.com/MemeLabs/strims/pkg/apis/network/v1/bootstrap"
	networkv1directory "github.com/MemeLabs/strims/pkg/apis/network/v1/directory"
	profilev1 "github.com/MemeLabs/strims/pkg/apis/profile/v1"
	replicationv1 "github.com/MemeLabs/strims/pkg/apis/replication/v1"
	"github.com/MemeLabs/strims/pkg/apis/type/certificate"
	videov1errors "github.com/MemeLabs/strims/pkg/apis/video/v1/errors"
)

// Cluster is the fleet's cluster.
type Cluster interface {
	Nodes(ctx context.Context) ([]kube.Node, error)
	DeleteNode(ctx context.Context, name string) error
}

// SvcOptions say how to reach the relays and sign them in.
type SvcOptions struct {
	// Profile names the fleet's profile and its network.
	Profile string
	// Zone is Options.Zone. A relay's device has its host name, its Name
	// under Zone, and bootstrap clients dial the zone's own name.
	Zone string
	// Password is the fleet profile's.
	Password string
	// Home is the API URL of the home: a strims-svc of the fleet's
	// profile that holds its network's CA and pairs new relays.
	Home string
	// Port is the relays' API port; 0 is 8083.
	Port int
	// Timeout bounds each try of a read or an assignment through a relay's
	// API; 0 is 5 seconds.
	Timeout time.Duration
	// Dial dials an API; nil is svcapi.Dial.
	Dial func(ctx context.Context, url string) (*apis.FrontendClient, error)
	// Places places the swarms' viewers; nil places none.
	Places Places
	// Log gets the relays whose API fails other than by not answering or
	// being locked; nil discards them.
	Log *slog.Logger
}

// Places places viewers by their network.
type Places interface {
	// Place is where the network of prefix is, an IPv4 /24 (3 bytes) or
	// an IPv6 /48 (6 bytes).
	Place(prefix []byte) (geo.Place, bool)
}

// Svc is the relays as strims-svc nodes in the fleet's cluster, each a
// device of the fleet's profile. A relay is admitted, and only then dialed,
// while its cluster node has the name and one of the addresses of a node
// the accounts list.
type Svc struct {
	cluster Cluster
	o       SvcOptions
	mu      sync.Mutex
	// admitted are the admitted relays' cluster nodes by name, and names
	// their names by id, as the last Report found them.
	admitted map[string]kube.Node
	names    map[fleet.RelayID]string
	// devices are each relay's device, as its last unlock found it.
	devices map[string]uint64
	// home is a client of the home signed in to profile.
	home    *apis.FrontendClient
	profile *profilev1.Profile
	// relays are clients of the serving relays signed in to the profile,
	// by name.
	relays map[string]*relayClient
	// counters are each admitted relay's last read, by name.
	counters map[string]counters
	// listed are the swarms the home last listed, and key the fleet
	// network's key.
	listed map[fleet.SwarmID][]byte
	key    []byte
}

type relayClient struct {
	api netip.Addr
	c   *apis.FrontendClient
}

// counters are a relay's byte counters at a time, its links' and each
// listed swarm's upload, the stream rates it measures, the listed swarms it
// seeds from a push, and those assigned to it.
type counters struct {
	at       int64
	written  uint64
	uploads  map[fleet.SwarmID]uint64
	rates    map[fleet.SwarmID]uint64
	ingress  map[fleet.SwarmID]bool
	assigned map[fleet.SwarmID]bool
}

var _ Relays = (*Svc)(nil)

// NewSvc is the relays of cluster that o describes.
func NewSvc(cluster Cluster, o SvcOptions) (*Svc, error) {
	switch {
	case o.Profile == "" || o.Zone == "" || o.Password == "" || o.Home == "":
		return nil, errors.New("live: the relays need a profile, a zone, a password and a home")
	}
	if o.Port == 0 {
		o.Port = 8083
	}
	if o.Timeout <= 0 {
		o.Timeout = 5 * time.Second
	}
	if o.Dial == nil {
		o.Dial = svcapi.Dial
	}
	if o.Log == nil {
		o.Log = slog.New(slog.DiscardHandler)
	}
	return &Svc{
		cluster: cluster, o: o, admitted: map[string]kube.Node{}, names: map[fleet.RelayID]string{}, devices: map[string]uint64{},
		relays: map[string]*relayClient{}, counters: map[string]counters{},
	}, nil
}

// relayOf is the name of the relay whose device is named device.
func (s *Svc) relayOf(device string) (string, bool) {
	name, ok := strings.CutSuffix(device, "."+s.o.Zone)
	return name, ok && relayName(name)
}

// Report reads the admitted relays through their APIs, never starting a
// relay's session: one that joins the profile's running session and whose
// metrics and autoseed read serves, and one whose API answers but runs no
// session to join is locked. The relays' metrics give the swarms the home
// lists (Swarms), with rates since their last read; a relay's swarms are
// those its fleet rules name while its autoseed is enabled, and its
// ingress those it runs with a publisher. A relay not read keeps its last
// read's swarms, at no rate, and its ingress unless it is locked; with none
// ever read Swarms is empty.
// Leftovers are relays' cluster nodes that no listed node has, or that
// have none of its addresses, and relays' devices of names no listed node
// has, or not a live relay's own.
func (s *Svc) Report(ctx context.Context, nodes []Node, complete bool) (*Reading, error) {
	knodes, err := s.cluster.Nodes(ctx)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	listed := map[string]Node{}
	for _, n := range nodes {
		listed[n.Name] = n
	}
	for name := range s.devices {
		if _, ok := listed[name]; !ok {
			delete(s.devices, name)
		}
	}
	left := map[string]*fleet.Leftover{}
	leftover := func(name string) *fleet.Leftover {
		if left[name] == nil {
			left[name] = &fleet.Leftover{Name: name}
		}
		return left[name]
	}
	s.admitted, s.names = map[string]kube.Node{}, map[fleet.RelayID]string{}
	for _, k := range knodes {
		if !relayName(k.Name) {
			continue
		}
		n, ok := listed[k.Name]
		switch {
		case ok && slices.ContainsFunc(k.ExternalIPs, func(a netip.Addr) bool { return slices.Contains(n.IPs, a) }):
			s.admitted[k.Name] = k
			s.names[n.ID] = k.Name
		case complete && (!ok || len(n.IPs) > 0):
			leftover(k.Name).Node = true
		}
	}

	r := &Reading{}
	names := slices.Sorted(maps.Keys(s.admitted))
	reports := make([]fleet.RelayReport, len(names))
	reads := make([]*relayRead, len(names))
	var wg sync.WaitGroup
	for i, name := range names {
		k := s.admitted[name]
		reports[i] = fleet.RelayReport{ID: listed[name].ID}
		if !k.API.IsValid() {
			continue
		}
		c := s.relays[name]
		delete(s.relays, name)
		wg.Go(func() { reads[i] = s.readRelay(ctx, k, c) })
	}
	wg.Wait()
	for name, c := range s.relays {
		c.c.Close()
		delete(s.relays, name)
	}
	for name := range s.counters {
		if _, ok := s.admitted[name]; !ok {
			delete(s.counters, name)
		}
	}
	for i, rd := range reads {
		switch {
		case rd == nil:
			continue
		case rd.err == nil:
			reports[i].Serving = true
			s.relays[names[i]] = rd.client
			continue
		case errors.Is(rd.err, errLocked):
			reports[i].Locked = true
			// Its rules outlive its session, but not its uploads and rates.
			if c, ok := s.counters[names[i]]; ok {
				c.uploads, c.rates, c.ingress = nil, nil, nil
				s.counters[names[i]] = c
			}
		case !errors.Is(rd.err, errUnanswered):
			s.o.Log.Warn("a relay's API fails", "relay", names[i], "err", rd.err)
		}
		reads[i] = nil
	}
	var lerr error
	if slices.ContainsFunc(reads, func(rd *relayRead) bool { return rd != nil }) || len(s.counters) > 0 {
		var listed map[fleet.SwarmID][]byte
		if listed, lerr = s.listedSwarms(ctx); lerr == nil {
			s.listed = listed
		}
		r.Swarms = s.swarms(names, reads, reports)
	}
	r.Relays = reports

	var herr error
	if complete {
		var devices []*profilev1.Device
		devices, herr = s.homeDevices(ctx)
		for _, d := range devices {
			name, ok := s.relayOf(d.Device)
			if !ok {
				continue
			}
			_, live := listed[name]
			own, known := s.devices[name]
			if !live || known && d.Id != own {
				l := leftover(name)
				l.Devices = append(l.Devices, d.Id)
			}
		}
	}
	for _, name := range slices.Sorted(maps.Keys(left)) {
		r.Leftovers = append(r.Leftovers, *left[name])
	}
	return r, errors.Join(lerr, herr)
}

// metricsFields are the parts of a relay's metrics Report reads.
var metricsFields = []string{
	"time", "node.driver.bytes_written", "node.networks.index",
	"node.runner.swarms.id", "node.runner.swarms.upload_bytes", "node.runner.swarms.publishers",
	"node.runner.swarms.stream_rate",
}

type relayRead struct {
	client *relayClient
	m      *metricsv1.Metrics
	// rules are the relay's autoseed rules, which seed while seeding.
	rules   []*autoseedv1.Rule
	seeding bool
	err     error
}

// readRelay reads k's metrics and autoseed through c, or a client it joins
// if c is nil or another address's, and through a new one if c's
// connection closed, as a restarted relay's does. A client that fails is
// closed.
func (s *Svc) readRelay(ctx context.Context, k kube.Node, c *relayClient) *relayRead {
	rd := s.read(ctx, k, c)
	if c != nil && svcapi.Closed(rd.err) {
		rd = s.read(ctx, k, nil)
	}
	return rd
}

// read is one try of readRelay, within s.o.Timeout.
func (s *Svc) read(ctx context.Context, k kube.Node, c *relayClient) *relayRead {
	ctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
	defer cancel()
	c, err := s.signedIn(ctx, k, c)
	if err != nil {
		return &relayRead{err: err}
	}
	res := &metricsv1.ReadMetricsResponse{}
	rules := &autoseedv1.ListRulesResponse{}
	config := &autoseedv1.GetConfigResponse{}
	err = c.c.Metrics.ReadMetrics(ctx, &metricsv1.ReadMetricsRequest{Fields: metricsFields}, res)
	if err == nil {
		err = c.c.Autoseed.ListRules(ctx, &autoseedv1.ListRulesRequest{}, rules)
	}
	if err == nil {
		err = c.c.Autoseed.GetConfig(ctx, &autoseedv1.GetConfigRequest{}, config)
	}
	if err != nil {
		c.c.Close()
		return &relayRead{err: err}
	}
	return &relayRead{client: c, m: res.Metrics, rules: rules.Rules, seeding: config.GetConfig().GetEnable()}
}

var (
	// errLocked is a relay whose API answers but runs no session of the
	// profile to join.
	errLocked = errors.New("its API runs no session of the profile")
	// errUnanswered is a relay whose API doesn't answer.
	errUnanswered = errors.New("its API doesn't answer")
)

// signedIn is c, or if c is nil or another address's, a new client of k's
// API joined to the profile's running session. A client it replaces is
// closed.
func (s *Svc) signedIn(ctx context.Context, k kube.Node, c *relayClient) (*relayClient, error) {
	if c != nil && c.api == k.API {
		return c, nil
	}
	if c != nil {
		c.c.Close()
	}
	fc, err := s.o.Dial(ctx, s.url(k.API))
	if err != nil {
		return nil, fmt.Errorf("%w: %w", errUnanswered, err)
	}
	err = fc.Auth.SignIn(ctx, s.signIn(true), &authv1.SignInResponse{})
	switch {
	case svcapi.Is(err, authv1errors.ErrorCode_NOT_RUNNING), svcapi.Is(err, daov1errors.ErrorCode_INVALID_CREDENTIALS):
		fc.Close()
		return nil, errLocked
	case err != nil:
		fc.Close()
		return nil, fmt.Errorf("signing in: %w", err)
	}
	return &relayClient{api: k.API, c: fc}, nil
}

// swarmIDs is the encoding of swarm ids in swarm URIs and fleet.SwarmID.
var swarmIDs = base32.StdEncoding.WithPadding(base32.NoPadding)

// listedSwarms are the ids of the fleet network's media listings at the
// home, each rendition's swarm among them.
func (s *Svc) listedSwarms(ctx context.Context) (map[fleet.SwarmID][]byte, error) {
	ids := map[fleet.SwarmID][]byte{}
	err := s.atHome(ctx, func(ctx context.Context, home *apis.FrontendClient) error {
		key, err := s.networkKey(ctx, home)
		if key == nil {
			return err
		}
		res := &networkv1directory.FrontendGetListingsResponse{}
		req := &networkv1directory.FrontendGetListingsRequest{
			ContentTypes: []networkv1directory.ListingContentType{networkv1directory.ListingContentType_LISTING_CONTENT_TYPE_MEDIA},
			NetworkKeys:  [][]byte{key},
		}
		if err := home.Directory.GetListings(ctx, req, res); err != nil {
			return fmt.Errorf("listings: %w", err)
		}
		for _, nl := range res.Listings {
			if !bytes.Equal(nl.GetNetwork().GetKey(), key) {
				continue
			}
			for _, l := range nl.Listings {
				uris := []string{l.GetListing().GetMedia().GetSwarmUri()}
				for _, rd := range l.GetSnippet().GetRenditions() {
					uris = append(uris, rd.GetSwarmUri())
				}
				for _, uri := range uris {
					if id, ok := swarmID(uri); ok {
						ids[fleet.SwarmID(swarmIDs.EncodeToString(id))] = id
					}
				}
			}
		}
		return nil
	})
	return ids, err
}

// networkKey is the key of the fleet's network, which it keeps in s.key:
// nil while the home holds none.
func (s *Svc) networkKey(ctx context.Context, home *apis.FrontendClient) ([]byte, error) {
	list := &networkv1.ListNetworksResponse{}
	if err := home.Network.List(ctx, &networkv1.ListNetworksRequest{}, list); err != nil {
		return nil, fmt.Errorf("listing networks: %w", err)
	}
	i := slices.IndexFunc(list.Networks, func(n *networkv1.Network) bool { return n.GetServerConfig().GetName() == s.o.Profile })
	if i < 0 {
		return nil, nil
	}
	key, err := rootKey(list.Networks[i].Certificate)
	if err != nil {
		return nil, err
	}
	s.key = key
	return key, nil
}

// rootKey is the key of c's root, the network's.
func rootKey(c *certificate.Certificate) ([]byte, error) {
	for c.GetParent() != nil {
		c = c.GetParent()
	}
	body := &certificate.CertificateBody{}
	if err := proto.Unmarshal(c.GetBody(), body); err != nil {
		return nil, fmt.Errorf("the network's certificate: %w", err)
	}
	if len(body.Key) == 0 {
		return nil, errors.New("the network's certificate has no key")
	}
	return body.Key, nil
}

// swarmID is the id in a swarm's magnet URI.
func swarmID(uri string) ([]byte, bool) {
	u, err := url.Parse(uri)
	if err != nil || !strings.EqualFold(u.Scheme, "magnet") {
		return nil, false
	}
	enc, ok := strings.CutPrefix(u.Query().Get("xt"), "urn:ppspp:")
	if !ok {
		return nil, false
	}
	id, err := swarmIDs.DecodeString(strings.ToUpper(enc))
	return id, err == nil && len(id) > 0
}

// rate is the Mbps between two readings of a byte counter: false for none,
// or one that went back.
func rate(from, to int64, a, b uint64) (float64, bool) {
	if to <= from || b < a {
		return 0, false
	}
	return float64(b-a) * 8 / 1e6 / (float64(to-from) / 1e9), true
}

// swarms reports the listed swarms, filling in reports the relays' egress
// and swarms from reads, a nil read a relay unread. Each viewer counts
// once, by its host hash, at its place. A swarm's bitrate is the highest
// stream rate a relay measures of it.
func (s *Svc) swarms(names []string, reads []*relayRead, reports []fleet.RelayReport) []fleet.SwarmReport {
	out := make(map[fleet.SwarmID]*fleet.SwarmReport, len(s.listed))
	for id := range s.listed {
		out[id] = &fleet.SwarmReport{ID: id}
	}
	holders := map[[sha256.Size]byte]map[[4]byte][]byte{}
	for i, name := range names {
		r, rd := &reports[i], reads[i]
		last, had := s.counters[name]
		now := last
		if rd != nil {
			m := rd.m
			now = counters{
				at: m.GetTime(), written: m.GetNode().GetDriver().GetBytesWritten(),
				uploads: map[fleet.SwarmID]uint64{}, rates: map[fleet.SwarmID]uint64{}, ingress: map[fleet.SwarmID]bool{}, assigned: map[fleet.SwarmID]bool{},
			}
			for _, sw := range m.GetNode().GetRunner().GetSwarms() {
				id := fleet.SwarmID(swarmIDs.EncodeToString(sw.Id))
				if out[id] == nil {
					continue
				}
				now.uploads[id] += sw.UploadBytes
				now.rates[id] = max(now.rates[id], sw.StreamRate)
				now.ingress[id] = now.ingress[id] || sw.Publishers > 0
			}
			for _, rule := range rd.rules {
				if id := fleet.SwarmID(swarmIDs.EncodeToString(rule.SwarmId)); rd.seeding && fleetRule(rule, s.key) && out[id] != nil {
					now.assigned[id] = true
				}
			}
			if had {
				r.EgressMbps, _ = rate(last.at, now.at, last.written, now.written)
			}
			s.counters[name] = now
			addHolders(holders, m)
		} else if !had {
			continue
		}
		for id, rate := range now.rates {
			if sr := out[id]; sr != nil {
				sr.BitrateMbps = max(sr.BitrateMbps, float64(rate)*8/1e6)
			}
		}
		for _, id := range slices.Sorted(maps.Keys(now.assigned)) {
			if sr := out[id]; sr != nil {
				r.Swarms = append(r.Swarms, id)
				sr.Relays = append(sr.Relays, r.ID)
			}
		}
		for _, id := range slices.Sorted(maps.Keys(now.uploads)) {
			sr := out[id]
			if sr == nil {
				continue
			}
			if now.ingress[id] {
				r.Ingress = append(r.Ingress, id)
				if sr.Ingress == nil {
					id := r.ID
					sr.Ingress = &id
				}
			}
			if prev, ok := last.uploads[id]; rd != nil && had && ok {
				if mbps, ok := rate(last.at, now.at, prev, now.uploads[id]); ok {
					sr.Egress = append(sr.Egress, fleet.RelayRate{Relay: r.ID, Mbps: mbps})
				}
			}
		}
	}
	var res []fleet.SwarmReport
	for _, id := range slices.Sorted(maps.Keys(out)) {
		sr := out[id]
		at := map[geo.Place]int{}
		for _, prefix := range holders[sha256.Sum256(s.listed[id])] {
			p, ok := geo.Place{}, false
			if s.o.Places != nil && len(prefix) > 0 {
				p, ok = s.o.Places.Place(prefix)
			}
			if ok {
				at[p]++
			} else {
				sr.Unplaced++
			}
		}
		for _, p := range slices.SortedFunc(maps.Keys(at), func(a, b geo.Place) int {
			return cmp.Or(cmp.Compare(a.Hub, b.Hub), cmp.Compare(a.SpurKm, b.SpurKm))
		}) {
			sr.Viewers = append(sr.Viewers, fleet.PlaceCount{Place: p, N: at[p]})
		}
		res = append(res, *sr)
	}
	return res
}

// addHolders adds m's index holders to holders, by hash and host, keeping
// a host's first prefix.
func addHolders(holders map[[sha256.Size]byte]map[[4]byte][]byte, m *metricsv1.Metrics) {
	for _, n := range m.GetNode().GetNetworks() {
		for _, ih := range n.Index {
			if len(ih.Hash) != sha256.Size {
				continue
			}
			h := [sha256.Size]byte(ih.Hash)
			if holders[h] == nil {
				holders[h] = map[[4]byte][]byte{}
			}
			for _, x := range ih.Holders {
				if len(x.Host) != 4 {
					continue
				}
				if _, seen := holders[h][[4]byte(x.Host)]; !seen {
					holders[h][[4]byte(x.Host)] = x.Prefix
				}
			}
		}
	}
}

func (s *Svc) url(api netip.Addr) string {
	return fmt.Sprintf("ws://%s/api", netip.AddrPortFrom(api, uint16(s.o.Port)))
}

// signIn signs in to the profile, with join only joining its running
// session.
func (s *Svc) signIn(join bool) *authv1.SignInRequest {
	return &authv1.SignInRequest{Join: join, Credentials: &authv1.SignInRequest_Password_{
		Password: &authv1.SignInRequest_Password{Name: s.o.Profile, Password: s.o.Password},
	}}
}

// Unlock signs node's relay in to the fleet's profile, which starts its
// session, and pairs it first if its store lacks the profile. A pairing
// token carries the profile's key: each goes to one relay, over the
// cluster's network, and never into an error or a log.
func (s *Svc) Unlock(ctx context.Context, node Node) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	k, ok := s.admitted[node.Name]
	if !ok || !k.API.IsValid() {
		return fmt.Errorf("live: no relay of %s is admitted: %w", node.Name, cloud.ErrNotFound)
	}
	ctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
	defer cancel()
	delete(s.devices, node.Name)
	relay, err := s.o.Dial(ctx, s.url(k.API))
	if err != nil {
		return fmt.Errorf("live: %s: %w", node.Name, err)
	}
	defer relay.Close()
	req := s.signIn(false)
	err = relay.Auth.SignIn(ctx, req, &authv1.SignInResponse{})
	if svcapi.Is(err, daov1errors.ErrorCode_INVALID_CREDENTIALS) {
		var token *authv1.PairingToken
		if token, err = s.pairingToken(ctx); err != nil {
			return err
		}
		req.GetPassword().PairingToken = token
		err = relay.Auth.SignIn(ctx, req, &authv1.SignInResponse{})
	}
	if err != nil {
		return fmt.Errorf("live: signing %s in: %w", node.Name, err)
	}
	devices := &profilev1.ListDevicesResponse{}
	if err := relay.Profile.ListDevices(ctx, &profilev1.ListDevicesRequest{}, devices); err != nil {
		return fmt.Errorf("live: %s's device: %w", node.Name, err)
	}
	if id := devices.GetCurrentDevice().GetId(); id != 0 {
		s.devices[node.Name] = id
	}
	return nil
}

// Forget deletes l's devices at the home and its cluster node.
func (s *Svc) Forget(ctx context.Context, l fleet.Leftover) error {
	if !relayName(l.Name) {
		return fmt.Errorf("live: %q isn't a relay's name", l.Name)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	ctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
	defer cancel()
	var errs []error
	if len(l.Devices) > 0 {
		errs = append(errs, s.atHome(ctx, func(ctx context.Context, home *apis.FrontendClient) error {
			for _, id := range l.Devices {
				err := home.Profile.DeleteDevice(ctx, &profilev1.DeleteDeviceRequest{Id: id}, &profilev1.DeleteDeviceResponse{})
				if err != nil && !svcapi.Is(err, daov1errors.ErrorCode_RECORD_NOT_FOUND) {
					return fmt.Errorf("deleting device %d: %w", id, err)
				}
			}
			return nil
		}))
	}
	if l.Node {
		errs = append(errs, s.cluster.DeleteNode(ctx, l.Name))
	}
	return errors.Join(errs...)
}

// fleetRule is whether r is a rule of the fleet's, on its network of key
// with the empty salt: one that seeds the video swarm it names.
func fleetRule(r *autoseedv1.Rule, key []byte) bool {
	return len(key) > 0 && bytes.Equal(r.NetworkKey, key) && len(r.Salt) == 0
}

// ruleLabel labels the rules Assign creates.
const ruleLabel = "fleetd"

// Assign has relay seed swarm by a fleet rule naming it, and enables its
// autoseed. Rules of swarms the home no longer lists go first. A relay
// with fleet.MaxSwarms rules of listed swarms is full.
func (s *Svc) Assign(ctx context.Context, swarm fleet.SwarmID, relay fleet.RelayID) error {
	id, err := swarmIDs.DecodeString(string(swarm))
	if err != nil || len(id) == 0 {
		return fmt.Errorf("live: swarm %q: %v", swarm, err)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.atRelay(ctx, relay, func(ctx context.Context, c *apis.FrontendClient, key []byte, rules []*autoseedv1.Rule) error {
		has, listed := false, 0
		for _, r := range rules {
			switch {
			case !fleetRule(r, key):
			case bytes.Equal(r.SwarmId, id):
				has = true
			case s.listed != nil && s.listed[fleet.SwarmID(swarmIDs.EncodeToString(r.SwarmId))] == nil:
				if err := deleteRule(ctx, c, r.Id); err != nil {
					return err
				}
			default:
				listed++
			}
		}
		if !has {
			if listed >= fleet.MaxSwarms {
				return fleet.ErrFull
			}
			req := &autoseedv1.CreateRuleRequest{Rule: &autoseedv1.Rule{NetworkKey: key, SwarmId: id, Label: ruleLabel}}
			err := c.Autoseed.CreateRule(ctx, req, &autoseedv1.CreateRuleResponse{})
			if svcapi.Is(err, videov1errors.ErrorCode_TOO_MANY_AUTOSEED_RULES) {
				return fleet.ErrFull
			} else if err != nil {
				return fmt.Errorf("creating a rule: %w", err)
			}
		}
		config := &autoseedv1.GetConfigResponse{}
		if err := c.Autoseed.GetConfig(ctx, &autoseedv1.GetConfigRequest{}, config); err != nil {
			return fmt.Errorf("autoseed's config: %w", err)
		}
		if config.GetConfig().GetEnable() {
			return nil
		}
		req := &autoseedv1.SetConfigRequest{Config: &autoseedv1.Config{Enable: true}}
		if err := c.Autoseed.SetConfig(ctx, req, &autoseedv1.SetConfigResponse{}); err != nil {
			return fmt.Errorf("enabling autoseed: %w", err)
		}
		return nil
	})
}

// Unassign deletes relay's fleet rules naming swarm.
func (s *Svc) Unassign(ctx context.Context, swarm fleet.SwarmID, relay fleet.RelayID) error {
	id, err := swarmIDs.DecodeString(string(swarm))
	if err != nil || len(id) == 0 {
		return fmt.Errorf("live: swarm %q: %v", swarm, err)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.atRelay(ctx, relay, func(ctx context.Context, c *apis.FrontendClient, key []byte, rules []*autoseedv1.Rule) error {
		for _, r := range rules {
			if fleetRule(r, key) && bytes.Equal(r.SwarmId, id) {
				if err := deleteRule(ctx, c, r.Id); err != nil {
					return err
				}
			}
		}
		return nil
	})
}

func deleteRule(ctx context.Context, c *apis.FrontendClient, id uint64) error {
	err := c.Autoseed.DeleteRule(ctx, &autoseedv1.DeleteRuleRequest{Id: id}, &autoseedv1.DeleteRuleResponse{})
	if err != nil && !svcapi.Is(err, videov1errors.ErrorCode_AUTOSEED_RULE_NOT_FOUND) {
		return fmt.Errorf("deleting rule %d: %w", id, err)
	}
	return nil
}

// atRelay calls f with a client of relay signed in to the profile, the
// fleet network's key and the relay's autoseed rules, within s.o.Timeout,
// retrying once if a cached client's connection closed. It keeps the
// client unless f fails.
func (s *Svc) atRelay(ctx context.Context, relay fleet.RelayID, f func(context.Context, *apis.FrontendClient, []byte, []*autoseedv1.Rule) error) error {
	name, ok := s.names[relay]
	k, admitted := s.admitted[name]
	if !ok || !admitted || !k.API.IsValid() {
		return fmt.Errorf("live: no relay %s/%s is admitted: %w", relay.Account, relay.Node, cloud.ErrNotFound)
	}
	key := s.key
	if key == nil {
		err := s.atHome(ctx, func(ctx context.Context, home *apis.FrontendClient) (err error) {
			key, err = s.networkKey(ctx, home)
			return err
		})
		if err != nil {
			return err
		}
		if key == nil {
			return errors.New("live: the home holds no fleet network")
		}
	}
	c := s.relays[name]
	delete(s.relays, name)
	for try := 0; ; try++ {
		had := c != nil
		tctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
		rc, err := s.callRelay(tctx, k, c, key, f)
		cancel()
		if err == nil || errors.Is(err, fleet.ErrFull) {
			s.relays[name] = rc
			return err
		}
		if had && try == 0 && ctx.Err() == nil && svcapi.Closed(err) {
			c = nil
			continue
		}
		return fmt.Errorf("live: %s: %w", name, err)
	}
}

func (s *Svc) callRelay(ctx context.Context, k kube.Node, c *relayClient, key []byte, f func(context.Context, *apis.FrontendClient, []byte, []*autoseedv1.Rule) error) (*relayClient, error) {
	c, err := s.signedIn(ctx, k, c)
	if err != nil {
		return nil, err
	}
	rules := &autoseedv1.ListRulesResponse{}
	err = c.c.Autoseed.ListRules(ctx, &autoseedv1.ListRulesRequest{}, rules)
	if err == nil {
		err = f(ctx, c.c, key, rules.Rules)
	}
	if err != nil && !errors.Is(err, fleet.ErrFull) {
		c.c.Close()
		return nil, err
	}
	return c, err
}

// atHome calls f with a client of the home signed in to the fleet's
// profile, signing it up first if the home lacks it, within s.o.Timeout
// and retrying once if a cached client's connection closed. A client f
// fails with is closed.
func (s *Svc) atHome(ctx context.Context, f func(context.Context, *apis.FrontendClient) error) error {
	for try := 0; ; try++ {
		had := s.home != nil
		tctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
		err := s.callHome(tctx, f)
		cancel()
		if err == nil {
			return nil
		}
		if had && try == 0 && ctx.Err() == nil && svcapi.Closed(err) {
			continue
		}
		return err
	}
}

func (s *Svc) callHome(ctx context.Context, f func(context.Context, *apis.FrontendClient) error) error {
	if s.home == nil {
		home, err := s.o.Dial(ctx, s.o.Home)
		if err != nil {
			return fmt.Errorf("live: the home: %w", err)
		}
		in := &authv1.SignInResponse{}
		err = home.Auth.SignIn(ctx, s.signIn(false), in)
		if svcapi.Is(err, daov1errors.ErrorCode_INVALID_CREDENTIALS) {
			up := &authv1.SignUpResponse{}
			err = home.Auth.SignUp(ctx, &authv1.SignUpRequest{Name: s.o.Profile, Password: s.o.Password}, up)
			in.Profile = up.Profile
		}
		if err != nil {
			home.Close()
			return fmt.Errorf("live: signing in at the home: %w", err)
		}
		s.home, s.profile = home, in.Profile
	}
	if err := f(ctx, s.home); err != nil {
		s.home.Close()
		s.home, s.profile = nil, nil
		return fmt.Errorf("live: the home: %w", err)
	}
	return nil
}

// homeDevices are the fleet profile's devices.
func (s *Svc) homeDevices(ctx context.Context) ([]*profilev1.Device, error) {
	res := &profilev1.ListDevicesResponse{}
	err := s.atHome(ctx, func(ctx context.Context, home *apis.FrontendClient) error {
		return home.Profile.ListDevices(ctx, &profilev1.ListDevicesRequest{}, res)
	})
	return res.Devices, err
}

// pairingToken is a new token from the home, which first makes sure the
// profile has its network and a bootstrap client of the relays.
func (s *Svc) pairingToken(ctx context.Context) (*authv1.PairingToken, error) {
	var token *authv1.PairingToken
	err := s.atHome(ctx, func(ctx context.Context, home *apis.FrontendClient) error {
		network, err := s.network(ctx, home)
		if err != nil {
			return err
		}
		if err := s.bootstrap(ctx, home); err != nil {
			return err
		}
		res := &replicationv1.CreatePairingTokenResponse{}
		if err := home.Replication.CreatePairingToken(ctx, &replicationv1.CreatePairingTokenRequest{NetworkId: network}, res); err != nil {
			return fmt.Errorf("pairing: %w", err)
		}
		if token = res.Token; token == nil {
			return errors.New("pairing: no token")
		}
		return nil
	})
	return token, err
}

// network is the id of the fleet's network, which it creates if the home
// holds no CA of one.
func (s *Svc) network(ctx context.Context, home *apis.FrontendClient) (uint64, error) {
	list := &networkv1.ListNetworksResponse{}
	if err := home.Network.List(ctx, &networkv1.ListNetworksRequest{}, list); err != nil {
		return 0, fmt.Errorf("listing networks: %w", err)
	}
	for _, n := range list.Networks {
		if n.GetServerConfig().GetName() == s.o.Profile {
			return n.Id, nil
		}
	}
	created := &networkv1.CreateServerResponse{}
	if err := home.Network.CreateServer(ctx, &networkv1.CreateServerRequest{Name: s.o.Profile}, created); err != nil {
		return 0, fmt.Errorf("creating the network: %w", err)
	}
	return created.GetNetwork().GetId(), nil
}

// bootstrap makes sure the profile has a bootstrap client of the relays.
func (s *Svc) bootstrap(ctx context.Context, home *apis.FrontendClient) error {
	key := s.profile.GetKey().GetPublic()
	if len(key) == 0 {
		return errors.New("the profile has no key")
	}
	url := "wss://" + s.o.Zone + "/" + hex.EncodeToString(key)
	list := &networkv1bootstrap.ListBootstrapClientsResponse{}
	if err := home.Bootstrap.ListClients(ctx, &networkv1bootstrap.ListBootstrapClientsRequest{}, list); err != nil {
		return fmt.Errorf("listing bootstrap clients: %w", err)
	}
	for _, c := range list.BootstrapClients {
		if c.GetWebsocketOptions().GetUrl() == url {
			return nil
		}
	}
	req := &networkv1bootstrap.CreateBootstrapClientRequest{ClientOptions: &networkv1bootstrap.CreateBootstrapClientRequest_WebsocketOptions{
		WebsocketOptions: &networkv1bootstrap.BootstrapClientWebSocketOptions{Url: url},
	}}
	if err := home.Bootstrap.CreateClient(ctx, req, &networkv1bootstrap.CreateBootstrapClientResponse{}); err != nil {
		return fmt.Errorf("creating a bootstrap client: %w", err)
	}
	return nil
}
