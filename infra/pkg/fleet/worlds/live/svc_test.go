// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package live

import (
	"bytes"
	"cmp"
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"maps"
	"net/netip"
	"reflect"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/MemeLabs/protobuf/pkg/rpc"
	"google.golang.org/protobuf/proto"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
	"github.com/MemeLabs/strims/infra/pkg/svcapi"
	"github.com/MemeLabs/strims/infra/pkg/svcapi/svcapitest"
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
	"github.com/MemeLabs/strims/pkg/apis/type/key"
	videov1errors "github.com/MemeLabs/strims/pkg/apis/video/v1/errors"
)

// store is a strims-svc's store as Svc uses it. Its profile's devices are
// its home's, which stand for every store's replicated copy.
type store struct {
	mu       *sync.Mutex
	ids      *uint64
	device   string
	home     *store
	profile  *profilev1.Profile
	password string
	self     uint64
	devices  map[uint64]*profilev1.Device
	networks []*networkv1.Network
	clients  []*networkv1bootstrap.BootstrapClient
	// metrics are the node's, listings its directory's, which fail while
	// listFail.
	metrics  *metricsv1.Metrics
	listings []*networkv1directory.NetworkListings
	listFail bool
	// rules are its autoseed rules, at most maxRules (0 is 64), which seed
	// while seeding.
	rules    []*autoseedv1.Rule
	maxRules int
	seeding  bool
	// running is whether the profile's session runs, which a plain sign-in
	// or a pairing starts.
	running bool
	// tokens, pairs, signIns and joins count the store's.
	tokens, pairs, signIns, joins int
}

func (s *store) next() uint64 { *s.ids++; return *s.ids }

func refused[T ~int32](code T) error { return rpc.WrapError(errors.New("refused"), code) }

type fakeAuth struct {
	authv1.UnimplementedAuthFrontendService
	*store
	// in opens the connection's other services.
	in *atomic.Bool
}

func (s *fakeAuth) SignIn(_ context.Context, req *authv1.SignInRequest) (*authv1.SignInResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	p := req.GetPassword()
	if t := p.GetPairingToken(); t != nil {
		switch {
		case s.profile != nil:
			return nil, refused(daov1errors.ErrorCode_NAME_TAKEN)
		case t.GetAuth().GetName() != p.Name || p.Password != s.home.password:
			return nil, refused(daov1errors.ErrorCode_INVALID_CREDENTIALS)
		}
		s.profile, s.password, s.self, s.running = t.Profile, p.Password, s.next(), true
		s.home.devices[s.self] = &profilev1.Device{Id: s.self, Device: s.device}
		s.pairs++
		s.in.Store(true)
		return &authv1.SignInResponse{Profile: s.profile}, nil
	}
	switch {
	case s.profile == nil || p.Name != s.profile.Name || p.Password != s.password:
		return nil, refused(daov1errors.ErrorCode_INVALID_CREDENTIALS)
	case req.Join && !s.running:
		return nil, refused(authv1errors.ErrorCode_NOT_RUNNING)
	case req.Join:
		s.joins++
	default:
		s.running = true
		s.signIns++
	}
	s.in.Store(true)
	return &authv1.SignInResponse{Profile: s.profile}, nil
}

func (s *fakeAuth) SignUp(_ context.Context, req *authv1.SignUpRequest) (*authv1.SignUpResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.profile != nil {
		return nil, refused(daov1errors.ErrorCode_NAME_TAKEN)
	}
	s.profile = &profilev1.Profile{Name: req.Name, Key: &key.Key{Public: []byte{0xab, 0xcd}}}
	s.password, s.self, s.running = req.Password, s.next(), true
	s.devices[s.self] = &profilev1.Device{Id: s.self, Device: s.device}
	s.in.Store(true)
	return &authv1.SignUpResponse{Profile: s.profile}, nil
}

type fakeProfile struct {
	profilev1.UnimplementedProfileFrontendService
	*store
}

func (s *fakeProfile) ListDevices(context.Context, *profilev1.ListDevicesRequest) (*profilev1.ListDevicesResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	all := s.home.devices
	res := &profilev1.ListDevicesResponse{CurrentDevice: all[s.self]}
	for _, id := range slices.Sorted(maps.Keys(all)) {
		res.Devices = append(res.Devices, all[id])
	}
	return res, nil
}

func (s *fakeProfile) DeleteDevice(_ context.Context, req *profilev1.DeleteDeviceRequest) (*profilev1.DeleteDeviceResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	switch {
	case req.Id == s.self:
		return nil, refused(authv1errors.ErrorCode_CANNOT_DELETE_CURRENT_DEVICE)
	case s.home.devices[req.Id] == nil:
		return nil, refused(daov1errors.ErrorCode_RECORD_NOT_FOUND)
	}
	delete(s.home.devices, req.Id)
	return &profilev1.DeleteDeviceResponse{}, nil
}

type fakeNetwork struct {
	networkv1.UnimplementedNetworkFrontendService
	*store
}

func (s *fakeNetwork) List(context.Context, *networkv1.ListNetworksRequest) (*networkv1.ListNetworksResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return &networkv1.ListNetworksResponse{Networks: s.networks}, nil
}

func (s *fakeNetwork) CreateServer(_ context.Context, req *networkv1.CreateServerRequest) (*networkv1.CreateServerResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	root, err := proto.Marshal(&certificate.CertificateBody{Key: []byte{0xee, byte(len(s.networks))}})
	if err != nil {
		return nil, err
	}
	n := &networkv1.Network{Id: s.next(), ServerConfig: &networkv1.ServerConfig{Name: req.Name}, Certificate: &certificate.Certificate{Body: root}}
	s.networks = append(s.networks, n)
	return &networkv1.CreateServerResponse{Network: n}, nil
}

type fakeBootstrap struct {
	networkv1bootstrap.UnimplementedBootstrapFrontendService
	*store
}

func (s *fakeBootstrap) ListClients(context.Context, *networkv1bootstrap.ListBootstrapClientsRequest) (*networkv1bootstrap.ListBootstrapClientsResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return &networkv1bootstrap.ListBootstrapClientsResponse{BootstrapClients: s.clients}, nil
}

func (s *fakeBootstrap) CreateClient(_ context.Context, req *networkv1bootstrap.CreateBootstrapClientRequest) (*networkv1bootstrap.CreateBootstrapClientResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	c := &networkv1bootstrap.BootstrapClient{Id: s.next(), ClientOptions: &networkv1bootstrap.BootstrapClient_WebsocketOptions{WebsocketOptions: req.GetWebsocketOptions()}}
	s.clients = append(s.clients, c)
	return &networkv1bootstrap.CreateBootstrapClientResponse{BootstrapClient: c}, nil
}

type fakeReplication struct {
	replicationv1.UnimplementedReplicationFrontendService
	*store
}

func (s *fakeReplication) CreatePairingToken(_ context.Context, req *replicationv1.CreatePairingTokenRequest) (*replicationv1.CreatePairingTokenResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := slices.IndexFunc(s.networks, func(n *networkv1.Network) bool { return n.Id == req.NetworkId })
	if s.profile == nil || i < 0 {
		return nil, refused(daov1errors.ErrorCode_INVALID)
	}
	s.tokens++
	return &replicationv1.CreatePairingTokenResponse{Token: &authv1.PairingToken{
		Auth: &authv1.ServerUserThing{Name: s.profile.Name}, Profile: s.profile,
		Networks: []*networkv1.Network{{Id: s.networks[i].Id}}, Bootstraps: s.clients,
	}}, nil
}

type fakeMetrics struct {
	metricsv1.UnimplementedMetricsFrontendService
	*store
}

func (s *fakeMetrics) ReadMetrics(context.Context, *metricsv1.ReadMetricsRequest) (*metricsv1.ReadMetricsResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.profile == nil {
		return nil, refused(daov1errors.ErrorCode_INVALID)
	}
	return &metricsv1.ReadMetricsResponse{Metrics: proto.CloneOf(s.metrics)}, nil
}

type fakeDirectory struct {
	networkv1directory.UnimplementedDirectoryFrontendService
	*store
}

func (s *fakeDirectory) GetListings(_ context.Context, req *networkv1directory.FrontendGetListingsRequest) (*networkv1directory.FrontendGetListingsResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.listFail {
		return nil, refused(daov1errors.ErrorCode_INVALID)
	}
	res := &networkv1directory.FrontendGetListingsResponse{}
	for _, l := range s.listings {
		if slices.ContainsFunc(req.NetworkKeys, func(k []byte) bool { return bytes.Equal(k, l.Network.Key) }) {
			res.Listings = append(res.Listings, l)
		}
	}
	return res, nil
}

type fakeAutoseed struct {
	autoseedv1.UnimplementedAutoseedFrontendService
	*store
}

func (s *fakeAutoseed) signedIn() error {
	if s.profile == nil {
		return refused(daov1errors.ErrorCode_INVALID)
	}
	return nil
}

func (s *fakeAutoseed) GetConfig(context.Context, *autoseedv1.GetConfigRequest) (*autoseedv1.GetConfigResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return &autoseedv1.GetConfigResponse{Config: &autoseedv1.Config{Enable: s.seeding}}, s.signedIn()
}

func (s *fakeAutoseed) SetConfig(_ context.Context, req *autoseedv1.SetConfigRequest) (*autoseedv1.SetConfigResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.signedIn(); err != nil {
		return nil, err
	}
	s.seeding = req.GetConfig().GetEnable()
	return &autoseedv1.SetConfigResponse{Config: req.Config}, nil
}

func (s *fakeAutoseed) ListRules(context.Context, *autoseedv1.ListRulesRequest) (*autoseedv1.ListRulesResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	res := &autoseedv1.ListRulesResponse{}
	for _, r := range s.rules {
		res.Rules = append(res.Rules, proto.CloneOf(r))
	}
	return res, s.signedIn()
}

func (s *fakeAutoseed) CreateRule(_ context.Context, req *autoseedv1.CreateRuleRequest) (*autoseedv1.CreateRuleResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.signedIn(); err != nil {
		return nil, err
	}
	if len(s.rules) >= cmp.Or(s.maxRules, 64) {
		return nil, refused(videov1errors.ErrorCode_TOO_MANY_AUTOSEED_RULES)
	}
	r := proto.CloneOf(req.Rule)
	r.Id = s.next()
	s.rules = append(s.rules, r)
	return &autoseedv1.CreateRuleResponse{Rule: r}, nil
}

func (s *fakeAutoseed) DeleteRule(_ context.Context, req *autoseedv1.DeleteRuleRequest) (*autoseedv1.DeleteRuleResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.signedIn(); err != nil {
		return nil, err
	}
	i := slices.IndexFunc(s.rules, func(r *autoseedv1.Rule) bool { return r.Id == req.Id })
	if i < 0 {
		return nil, refused(videov1errors.ErrorCode_AUTOSEED_RULE_NOT_FOUND)
	}
	s.rules = slices.Delete(s.rules, i, i+1)
	return &autoseedv1.DeleteRuleResponse{}, nil
}

// register serves s's API on a connection, which like strims-svc's serves
// only auth until a sign-in on it succeeds.
func (s *store) register(r rpc.ServiceRegistry) {
	in := new(atomic.Bool)
	authv1.RegisterAuthFrontendService(r, &fakeAuth{store: s, in: in})
	g := gated{r, in}
	profilev1.RegisterProfileFrontendService(g, &fakeProfile{store: s})
	networkv1.RegisterNetworkFrontendService(g, &fakeNetwork{store: s})
	networkv1bootstrap.RegisterBootstrapFrontendService(g, &fakeBootstrap{store: s})
	replicationv1.RegisterReplicationFrontendService(g, &fakeReplication{store: s})
	metricsv1.RegisterMetricsFrontendService(g, &fakeMetrics{store: s})
	networkv1directory.RegisterDirectoryFrontendService(g, &fakeDirectory{store: s})
	autoseedv1.RegisterAutoseedFrontendService(g, &fakeAutoseed{store: s})
}

// gated registers methods that refuse calls until in is set.
type gated struct {
	rpc.ServiceRegistry
	in *atomic.Bool
}

func (g gated) RegisterMethod(name string, method any) {
	fn := reflect.ValueOf(method)
	t := fn.Type()
	g.ServiceRegistry.RegisterMethod(name, reflect.MakeFunc(t, func(args []reflect.Value) []reflect.Value {
		if g.in.Load() {
			return fn.Call(args)
		}
		out := make([]reflect.Value, t.NumOut())
		for i := range out {
			out[i] = reflect.Zero(t.Out(i))
		}
		err := fmt.Errorf("%s: not signed in", name)
		out[len(out)-1] = reflect.ValueOf(&err).Elem()
		return out
	}).Interface())
}

type cluster struct {
	nodes   []kube.Node
	deleted []string
}

func (c *cluster) Nodes(context.Context) ([]kube.Node, error) { return slices.Clone(c.nodes), nil }

func (c *cluster) DeleteNode(_ context.Context, name string) error {
	c.deleted = append(c.deleted, name)
	c.nodes = slices.DeleteFunc(c.nodes, func(n kube.Node) bool { return n.Name == name })
	return nil
}

const homeURL = "ws://home.strims:8083/api"

type svcFixture struct {
	mu      sync.Mutex
	ids     uint64
	home    *store
	stores  map[string]*store
	urls    map[string]string
	dmu     sync.Mutex
	dialed  []string
	cluster *cluster
	svc     *Svc
	nodes   []Node
}

func newSvcFixture(t *testing.T, places Places) *svcFixture {
	f := &svcFixture{stores: map[string]*store{}, urls: map[string]string{}, cluster: &cluster{}}
	f.home = f.store(t, "home", homeURL)
	var err error
	f.svc, err = NewSvc(f.cluster, SvcOptions{
		Profile: "fleet", Zone: zone, Password: "pw", Home: homeURL, Places: places,
		Dial: func(ctx context.Context, url string) (*apis.FrontendClient, error) {
			f.dmu.Lock()
			f.dialed = append(f.dialed, url)
			to, ok := f.urls[url]
			f.dmu.Unlock()
			if ok {
				return svcapi.Dial(ctx, to)
			}
			return nil, errors.New("unreachable")
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return f
}

func (f *svcFixture) store(t *testing.T, device, url string) *store {
	s := &store{mu: &f.mu, ids: &f.ids, device: device, home: f.home, devices: map[uint64]*profilev1.Device{}}
	if s.home == nil {
		s.home = s
	}
	f.stores[device] = s
	f.urls[url] = svcapitest.Serve(t, s.register)
	return s
}

// relay is a listed node with a relay whose API answers at api, with an
// empty store, in the cluster at ip.
func (f *svcFixture) relay(t *testing.T, name, ip, api string) *store {
	a := netip.MustParseAddr(api)
	s := f.store(t, name+"."+zone, "ws://"+api+":8083/api")
	f.nodes = append(f.nodes, Node{ID: fleet.RelayID{Account: "a", Node: name}, Name: name, IPs: []netip.Addr{netip.MustParseAddr(ip)}})
	f.cluster.nodes = append(f.cluster.nodes, kube.Node{Name: name, ExternalIPs: []netip.Addr{netip.MustParseAddr(ip)}, API: a})
	return s
}

// paired gives s the fleet's profile, its session not running.
func (f *svcFixture) paired(s *store) {
	s.profile, s.password = &profilev1.Profile{Name: "fleet"}, "pw"
}

// started gives s the fleet's profile and runs its session.
func (f *svcFixture) started(s *store) {
	f.paired(s)
	s.running = true
}

func (f *svcFixture) report(t *testing.T, complete bool) *Reading {
	t.Helper()
	r, err := f.svc.Report(context.Background(), f.nodes, complete)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestSvcAdmitsOnlyListedNodes(t *testing.T) {
	f := newSvcFixture(t, nil)
	// a's store lacks the profile, d's session doesn't run, and c's does.
	f.relay(t, "a", "203.0.113.1", "10.42.1.0")
	f.started(f.relay(t, "c", "203.0.113.3", "10.42.3.0"))
	d := f.relay(t, "d", "203.0.113.4", "10.42.5.0")
	f.paired(d)
	f.nodes = append(f.nodes, Node{ID: fleet.RelayID{Account: "a", Node: "b"}, Name: "b", IPs: []netip.Addr{netip.MustParseAddr("203.0.113.2")}})
	f.cluster.nodes = append(f.cluster.nodes,
		// An impostor of b, a gone relay's node and one no relay can be.
		kube.Node{Name: "b", ExternalIPs: []netip.Addr{netip.MustParseAddr("198.51.100.9")}, API: netip.MustParseAddr("10.42.2.0")},
		kube.Node{Name: "gone", ExternalIPs: []netip.Addr{netip.MustParseAddr("203.0.113.7")}, API: netip.MustParseAddr("10.42.4.0")},
		kube.Node{Name: "n5011-e868", ExternalIPs: []netip.Addr{netip.MustParseAddr("203.0.113.8")}, API: netip.MustParseAddr("10.42.9.0")},
	)
	r := f.report(t, false)
	want := []fleet.RelayReport{{ID: f.nodes[0].ID, Locked: true}, {ID: f.nodes[1].ID, Serving: true}, {ID: f.nodes[2].ID, Locked: true}}
	if !reflect.DeepEqual(r.Relays, want) || len(r.Leftovers) != 0 {
		t.Errorf("reading %+v, want %+v and no leftovers", r, want)
	}
	if d.running || d.signIns != 0 {
		t.Errorf("Report started d's session: running %v after %d sign-ins", d.running, d.signIns)
	}
	slices.Sort(f.dialed)
	if want := []string{"ws://10.42.1.0:8083/api", "ws://10.42.3.0:8083/api", "ws://10.42.5.0:8083/api", homeURL}; !slices.Equal(f.dialed, want) {
		t.Errorf("dialed %q, want %q", f.dialed, want)
	}
	if err := f.svc.Unlock(context.Background(), f.nodes[3]); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("unlocking the impostor: %v", err)
	}
	r = f.report(t, true)
	wantLeft := []fleet.Leftover{{Name: "b", Node: true}, {Name: "gone", Node: true}}
	if !reflect.DeepEqual(r.Leftovers, wantLeft) {
		t.Errorf("leftovers %+v, want %+v", r.Leftovers, wantLeft)
	}
	for _, url := range f.dialed {
		if url != homeURL && url != "ws://10.42.1.0:8083/api" && url != "ws://10.42.3.0:8083/api" && url != "ws://10.42.5.0:8083/api" {
			t.Errorf("dialed %s", url)
		}
	}
	for _, l := range r.Leftovers {
		if err := f.svc.Forget(context.Background(), l); err != nil {
			t.Fatal(err)
		}
	}
	if err := f.svc.Forget(context.Background(), fleet.Leftover{Name: "n5011-e868", Node: true}); err == nil {
		t.Error("forgot a node no relay can be")
	}
	if want := []string{"b", "gone"}; !slices.Equal(f.cluster.deleted, want) {
		t.Errorf("deleted %q, want %q", f.cluster.deleted, want)
	}
}

func TestSvcPairsThenSignsIn(t *testing.T) {
	f := newSvcFixture(t, nil)
	ctx := context.Background()
	a := f.relay(t, "a", "203.0.113.1", "10.42.1.0")
	f.report(t, false)
	if err := f.svc.Unlock(ctx, f.nodes[0]); err != nil {
		t.Fatal(err)
	}
	h := f.home
	if h.profile.GetName() != "fleet" || len(h.networks) != 1 || h.networks[0].ServerConfig.Name != "fleet" || h.tokens != 1 || a.pairs != 1 {
		t.Fatalf("home %q with networks %v and %d tokens, %d pairings", h.profile.GetName(), h.networks, h.tokens, a.pairs)
	}
	if len(h.clients) != 1 || h.clients[0].GetWebsocketOptions().GetUrl() != "wss://"+zone+"/abcd" {
		t.Errorf("bootstrap clients %v", h.clients)
	}
	if err := f.svc.Unlock(ctx, f.nodes[0]); err != nil {
		t.Fatal(err)
	}
	if h.tokens != 1 || a.signIns != 1 {
		t.Errorf("a second unlock minted %d tokens and signed in %d times", h.tokens, a.signIns)
	}
	// An operator signs in from a laptop, and a device names a relay under
	// another zone: neither is a relay's.
	h.devices[100] = &profilev1.Device{Id: 100, Device: "laptop"}
	h.devices[101] = &profilev1.Device{Id: 101, Device: "a.relay.example.org"}
	if r := f.report(t, true); len(r.Leftovers) != 0 {
		t.Errorf("leftovers %+v", r.Leftovers)
	}

	// a's store is lost: it pairs again, and its first device is left.
	first := a.self
	a.profile, a.running = nil, false
	if err := f.svc.Unlock(ctx, f.nodes[0]); err != nil {
		t.Fatal(err)
	}
	if h.tokens != 2 || len(h.networks) != 1 || len(h.clients) != 1 {
		t.Errorf("re-pairing: %d tokens, networks %v, clients %v", h.tokens, h.networks, h.clients)
	}
	r := f.report(t, true)
	if want := []fleet.Leftover{{Name: "a", Devices: []uint64{first}}}; !reflect.DeepEqual(r.Leftovers, want) {
		t.Fatalf("leftovers %+v, want %+v", r.Leftovers, want)
	}
	if err := f.svc.Forget(ctx, r.Leftovers[0]); err != nil {
		t.Fatal(err)
	}
	if h.devices[first] != nil || h.devices[a.self] == nil || len(f.cluster.deleted) != 0 {
		t.Errorf("devices %v, deleted nodes %v; want a's second alone kept", h.devices, f.cluster.deleted)
	}
	if err := f.svc.Forget(ctx, r.Leftovers[0]); err != nil {
		t.Errorf("forgetting again: %v", err)
	}

	// a's node goes.
	f.nodes = nil
	if r := f.report(t, false); len(r.Leftovers) != 0 || len(r.Relays) != 0 {
		t.Errorf("incomplete reading %+v", r)
	}
	r = f.report(t, true)
	if want := []fleet.Leftover{{Name: "a", Devices: []uint64{a.self}, Node: true}}; !reflect.DeepEqual(r.Leftovers, want) {
		t.Fatalf("leftovers %+v, want %+v", r.Leftovers, want)
	}
	if err := f.svc.Forget(ctx, r.Leftovers[0]); err != nil {
		t.Fatal(err)
	}
	if len(h.devices) != 3 || h.devices[h.self] == nil || h.devices[100] == nil || !slices.Equal(f.cluster.deleted, []string{"a"}) {
		t.Errorf("devices %v, deleted nodes %v; want the home's and the others kept and a deleted", h.devices, f.cluster.deleted)
	}
}

// TestSvcRestartedRelay finds a relay whose connection closed, as its
// restart closes it, locked in the same Report, and starts nothing.
func TestSvcRestartedRelay(t *testing.T) {
	f := newSvcFixture(t, nil)
	r1 := f.relay(t, "r1", "203.0.113.1", "10.42.1.0")
	f.started(r1)
	r1.metrics = &metricsv1.Metrics{}
	if r := f.report(t, false); !r.Relays[0].Serving {
		t.Fatalf("relays %+v", r.Relays)
	}
	f.mu.Lock()
	r1.running = false
	signIns := r1.signIns
	f.mu.Unlock()
	f.svc.relays["r1"].c.Close()
	r := f.report(t, false)
	if want := []fleet.RelayReport{{ID: f.nodes[0].ID, Locked: true}}; !reflect.DeepEqual(r.Relays, want) {
		t.Errorf("relays %+v, want %+v", r.Relays, want)
	}
	if r1.running || r1.signIns != signIns {
		t.Errorf("Report started r1's session: running %v after %d sign-ins", r1.running, r1.signIns)
	}
}

func TestSvcHomeDown(t *testing.T) {
	f := newSvcFixture(t, nil)
	f.relay(t, "a", "203.0.113.1", "10.42.1.0")
	f.cluster.nodes = append(f.cluster.nodes, kube.Node{Name: "gone"})
	delete(f.urls, homeURL)
	r, err := f.svc.Report(context.Background(), f.nodes, true)
	if err == nil || r == nil || len(r.Relays) != 1 || !reflect.DeepEqual(r.Leftovers, []fleet.Leftover{{Name: "gone", Node: true}}) {
		t.Errorf("Report = %+v, %v; want the relays and the cluster's leftovers with an error", r, err)
	}
	if err := f.svc.Unlock(context.Background(), f.nodes[0]); err == nil {
		t.Error("paired without a home")
	}
}

// places are the test's networks' places.
type places map[string]geo.Place

func (p places) Place(prefix []byte) (geo.Place, bool) {
	pl, ok := p[string(prefix)]
	return pl, ok
}

// TestSvcReadsSwarms reads the home's listed swarms, renditions included,
// from the relays' metrics: their ingress and relays, their viewers each
// once at its place or unplaced, rates from a relay's last read, none
// across a reset, and as bitrate the highest stream rate a relay reads. A
// relay whose metrics fail doesn't serve and keeps its last swarms and
// stream rates, a locked one keeps its swarms but not its ingress or rates,
// and a failed listing keeps the last.
func TestSvcReadsSwarms(t *testing.T) {
	london, tokyo := []byte{203, 0, 113}, []byte{0x20, 0x01, 0x0d, 0xb8, 0, 1}
	f := newSvcFixture(t, places{string(london): geo.At(geo.London), string(tokyo): geo.At(geo.Tokyo)})
	netKey := []byte{0xee, 1}
	root, err := proto.Marshal(&certificate.CertificateBody{Key: netKey})
	if err != nil {
		t.Fatal(err)
	}
	f.home.networks = []*networkv1.Network{
		{Id: 7, ServerConfig: &networkv1.ServerConfig{Name: "fleet"}, Certificate: &certificate.Certificate{Body: []byte("leaf"), Parent: &certificate.Certificate{Body: root}}},
	}
	a, b, c, dir := []byte("swarm-a"), []byte("swarm-b"), []byte("swarm-c"), []byte("directory")
	id := func(b []byte) fleet.SwarmID { return fleet.SwarmID(swarmIDs.EncodeToString(b)) }
	ida, idb, idc := id(a), id(b), id(c)
	uri := func(id fleet.SwarmID) string { return "magnet:?xt=urn:ppspp:" + string(id) + "&x.cs=1024" }
	media := func(id fleet.SwarmID, renditions ...fleet.SwarmID) *networkv1directory.NetworkListingsItem {
		item := &networkv1directory.NetworkListingsItem{Listing: &networkv1directory.Listing{Content: &networkv1directory.Listing_Media_{
			Media: &networkv1directory.Listing_Media{SwarmUri: uri(id)},
		}}}
		if len(renditions) > 0 {
			item.Snippet = &networkv1directory.ListingSnippet{}
			for _, r := range renditions {
				item.Snippet.Renditions = append(item.Snippet.Renditions, &networkv1directory.ListingRendition{SwarmUri: uri(r)})
			}
		}
		return item
	}
	f.home.listings = []*networkv1directory.NetworkListings{
		{Network: &networkv1directory.Network{Key: netKey}, Listings: []*networkv1directory.NetworkListingsItem{media(ida, ida, idc), media(idb), {Listing: &networkv1directory.Listing{}}}},
		{Network: &networkv1directory.Network{Key: []byte{0xdd}}, Listings: []*networkv1directory.NetworkListingsItem{media("AAAA")}},
	}
	r1 := f.relay(t, "r1", "203.0.113.1", "10.42.1.0")
	r2 := f.relay(t, "r2", "203.0.113.2", "10.42.2.0")
	f.started(r1)
	f.started(r2)
	holder := func(host byte, prefix []byte) *metricsv1.IndexHolder {
		return &metricsv1.IndexHolder{Host: []byte{host, 0, 0, 0}, Prefix: prefix}
	}
	held := func(id []byte, hs ...*metricsv1.IndexHolder) *metricsv1.IndexHolders {
		h := sha256.Sum256(id)
		return &metricsv1.IndexHolders{Hash: h[:], Holders: hs}
	}
	metrics := func(at int64, written uint64, swarms []*metricsv1.SwarmInfo, index ...*metricsv1.IndexHolders) *metricsv1.Metrics {
		return &metricsv1.Metrics{Time: at, Node: &metricsv1.NodeMetrics{
			Driver: &metricsv1.DriverMetrics{BytesWritten: written}, Runner: &metricsv1.RunnerMetrics{Swarms: swarms},
			Networks: []*metricsv1.NetworkInfo{{Index: index}},
		}}
	}
	const sec = int64(1e9)
	r1.metrics = metrics(100*sec, 1000,
		[]*metricsv1.SwarmInfo{{Id: a, UploadBytes: 1000, Publishers: 1, StreamRate: 562_500}, {Id: c, UploadBytes: 100, StreamRate: 250_000}, {Id: dir, UploadBytes: 9000}},
		held(a, holder(1, london), holder(2, []byte{198, 51, 100}), holder(3, nil)), held(b, holder(4, tokyo)), held(dir, holder(5, london)))
	r2.metrics = metrics(100*sec, 5000,
		[]*metricsv1.SwarmInfo{{Id: a, UploadBytes: 500, StreamRate: 500_000}, {Id: b, UploadBytes: 7}},
		held(a, holder(1, london), holder(6, london)), held(c, holder(7, tokyo)))
	// The relays' swarms are their fleet rules' while they seed: r2 runs b
	// without one, and r1's rules for b are another network's and salted.
	r1.rules = []*autoseedv1.Rule{
		{Id: 1, NetworkKey: netKey, SwarmId: c}, {Id: 2, NetworkKey: []byte{0xdd}, SwarmId: b}, {Id: 3, NetworkKey: netKey, SwarmId: b, Salt: []byte{1}},
	}
	r2.rules = []*autoseedv1.Rule{{Id: 4, NetworkKey: netKey, SwarmId: a}}
	r1.seeding, r2.seeding = true, true
	ctx := context.Background()
	r, err := f.svc.Report(ctx, f.nodes, false)
	if err != nil {
		t.Fatal(err)
	}
	id1, id2 := f.nodes[0].ID, f.nodes[1].ID
	want := []fleet.SwarmReport{
		{ID: ida, BitrateMbps: 4.5, Ingress: &id1, Relays: []fleet.RelayID{id2}, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 2}}, Unplaced: 2},
		{ID: idb, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.Tokyo), N: 1}}},
		{ID: idc, BitrateMbps: 2, Relays: []fleet.RelayID{id1}, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.Tokyo), N: 1}}},
	}
	slices.SortFunc(want, func(x, y fleet.SwarmReport) int { return strings.Compare(string(x.ID), string(y.ID)) })
	if !reflect.DeepEqual(r.Swarms, want) {
		t.Errorf("swarms %+v, want %+v", r.Swarms, want)
	}
	wantRelays := []fleet.RelayReport{
		{ID: id1, Serving: true, Swarms: []fleet.SwarmID{idc}, Ingress: []fleet.SwarmID{ida}},
		{ID: id2, Serving: true, Swarms: []fleet.SwarmID{ida}},
	}
	if !reflect.DeepEqual(r.Relays, wantRelays) {
		t.Errorf("relays %+v, want %+v", r.Relays, wantRelays)
	}
	f.mu.Lock()
	joins := r1.joins
	f.mu.Unlock()

	// Ten seconds on, r1 sent 12.5 MB, 6.25 MB of them to a, whose stream
	// it reads at 3 Mbit/s; r2's counters went back, and it reads none.
	// r3's API doesn't answer: it neither serves nor is locked.
	f.mu.Lock()
	r1.metrics = metrics(110*sec, 1000+12_500_000, []*metricsv1.SwarmInfo{{Id: a, UploadBytes: 1000 + 6_250_000, Publishers: 1, StreamRate: 375_000}, {Id: c, UploadBytes: 100}})
	r2.metrics = metrics(5*sec, 10, []*metricsv1.SwarmInfo{{Id: a, UploadBytes: 10}})
	f.mu.Unlock()
	f.nodes = append(f.nodes, Node{ID: fleet.RelayID{Account: "a", Node: "r3"}, Name: "r3", IPs: []netip.Addr{netip.MustParseAddr("203.0.113.3")}})
	f.cluster.nodes = append(f.cluster.nodes, kube.Node{Name: "r3", ExternalIPs: []netip.Addr{netip.MustParseAddr("203.0.113.3")}, API: netip.MustParseAddr("10.42.3.0")})
	if r, err = f.svc.Report(ctx, f.nodes, false); err != nil {
		t.Fatal(err)
	}
	if !near(r.Relays[0].EgressMbps, 10) || r.Relays[1].EgressMbps != 0 || !reflect.DeepEqual(r.Relays[2], fleet.RelayReport{ID: f.nodes[2].ID}) {
		t.Errorf("relays %+v", r.Relays)
	}
	swarmA := func() fleet.SwarmReport {
		return r.Swarms[slices.IndexFunc(r.Swarms, func(s fleet.SwarmReport) bool { return s.ID == ida })]
	}
	if e := swarmA().Egress; len(e) != 1 || e[0].Relay != id1 || !near(e[0].Mbps, 5) {
		t.Errorf("a's egress %+v", e)
	}
	if b := swarmA().BitrateMbps; !near(b, 3) {
		t.Errorf("a's bitrate %v, want 3", b)
	}
	f.mu.Lock()
	if r1.joins != joins {
		t.Errorf("%d joins after %d", r1.joins, joins)
	}

	// r1's metrics fail and the home's listing does: r1 keeps its swarms
	// and the swarms the last listing.
	r1.profile, f.home.listings = nil, nil
	f.home.listFail = true
	f.mu.Unlock()
	r, err = f.svc.Report(ctx, f.nodes[:2], false)
	if err == nil || strings.Contains(err.Error(), "r1") {
		t.Errorf("Report's error %v, want the listing's alone", err)
	}
	if r.Relays[0].Serving || !slices.Equal(r.Relays[0].Swarms, []fleet.SwarmID{idc}) || !slices.Equal(r.Relays[0].Ingress, []fleet.SwarmID{ida}) {
		t.Errorf("r1 %+v", r.Relays[0])
	}
	if len(r.Swarms) != 3 || r.Swarms[0].Ingress == nil || *r.Swarms[0].Ingress != id1 || r.Swarms[0].Egress != nil || !near(swarmA().BitrateMbps, 3) {
		t.Errorf("swarms %+v", r.Swarms)
	}

	// r1 comes back without its session, as after a restart: locked, it
	// keeps its swarms but seeds no push.
	f.mu.Lock()
	f.paired(r1)
	r1.running = false
	f.mu.Unlock()
	r, _ = f.svc.Report(ctx, f.nodes[:2], false)
	if !r.Relays[0].Locked || !slices.Equal(r.Relays[0].Swarms, []fleet.SwarmID{idc}) || r.Relays[0].Ingress != nil || r.Swarms[0].Ingress != nil || swarmA().BitrateMbps != 0 {
		t.Errorf("locked r1 %+v, swarms %+v", r.Relays[0], r.Swarms)
	}
}

func near(a, b float64) bool { return a > b-1e-9 && a < b+1e-9 }

func TestSvcAssigns(t *testing.T) {
	f := newSvcFixture(t, nil)
	r1 := f.relay(t, "r1", "203.0.113.1", "10.42.1.0")
	f.started(r1)
	r1.metrics = &metricsv1.Metrics{}
	// r2's session doesn't run.
	r2 := f.relay(t, "r2", "203.0.113.2", "10.42.2.0")
	f.paired(r2)
	ctx := context.Background()
	id1 := f.nodes[0].ID
	swarm := func(i int) ([]byte, fleet.SwarmID) {
		b := fmt.Appendf(nil, "swarm-%d", i)
		return b, fleet.SwarmID(swarmIDs.EncodeToString(b))
	}
	b0, s0 := swarm(0)
	if err := f.svc.Assign(ctx, s0, id1); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("assigning before a report: %v", err)
	}
	// The home holds no network yet: Assign finds its key.
	f.report(t, false)
	netKey := []byte{0xee, 1}
	root, err := proto.Marshal(&certificate.CertificateBody{Key: netKey})
	if err != nil {
		t.Fatal(err)
	}
	f.mu.Lock()
	f.home.networks = []*networkv1.Network{{Id: 7, ServerConfig: &networkv1.ServerConfig{Name: "fleet"}, Certificate: &certificate.Certificate{Body: root}}}
	var items []*networkv1directory.NetworkListingsItem
	for i := range fleet.MaxSwarms + 1 {
		_, id := swarm(i)
		items = append(items, &networkv1directory.NetworkListingsItem{Listing: &networkv1directory.Listing{Content: &networkv1directory.Listing_Media_{
			Media: &networkv1directory.Listing_Media{SwarmUri: "magnet:?xt=urn:ppspp:" + string(id)},
		}}})
	}
	f.home.listings = []*networkv1directory.NetworkListings{{Network: &networkv1directory.Network{Key: netKey}, Listings: items}}
	// Another network's rule and a salted one stay; one of a swarm no
	// listing names goes.
	r1.rules = []*autoseedv1.Rule{
		{Id: 100, NetworkKey: []byte{0xdd}, SwarmId: b0}, {Id: 101, NetworkKey: netKey, SwarmId: b0, Salt: []byte{1}},
		{Id: 102, NetworkKey: netKey, SwarmId: []byte("gone")},
	}
	f.mu.Unlock()
	if err := f.svc.Assign(ctx, s0, fleet.RelayID{Account: "a", Node: "x"}); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("assigning to an unknown relay: %v", err)
	}
	if err := f.svc.Assign(ctx, s0, f.nodes[1].ID); !errors.Is(err, errLocked) || r2.running {
		t.Errorf("assigning to r2: %v, running %v", err, r2.running)
	}
	for range 2 {
		if err := f.svc.Assign(ctx, s0, id1); err != nil {
			t.Fatal(err)
		}
	}
	f.report(t, false)
	f.mu.Lock()
	ids := func() []uint64 {
		var out []uint64
		for _, r := range r1.rules {
			out = append(out, r.Id)
		}
		return out
	}
	if got := ids(); len(got) != 3 || got[0] != 100 || got[1] != 101 {
		t.Errorf("rules %v", r1.rules)
	} else if r := r1.rules[2]; !bytes.Equal(r.NetworkKey, netKey) || !bytes.Equal(r.SwarmId, b0) || len(r.Salt) != 0 || r.Label != "fleetd" || !r1.seeding {
		t.Errorf("rule %v, seeding %v", r, r1.seeding)
	}
	f.mu.Unlock()
	relaysOf := func(r *Reading, id fleet.SwarmID) []fleet.RelayID {
		return r.Swarms[slices.IndexFunc(r.Swarms, func(s fleet.SwarmReport) bool { return s.ID == id })].Relays
	}
	r := f.report(t, false)
	if !slices.Equal(r.Relays[0].Swarms, []fleet.SwarmID{s0}) || !slices.Equal(relaysOf(r, s0), []fleet.RelayID{id1}) {
		t.Errorf("relays %+v, swarms %+v", r.Relays, r.Swarms)
	}

	// Autoseed disabled, the rules seed nothing.
	f.mu.Lock()
	r1.seeding = false
	f.mu.Unlock()
	if r := f.report(t, false); r.Relays[0].Swarms != nil || relaysOf(r, s0) != nil {
		t.Errorf("disabled: relays %+v, swarms %+v", r.Relays, r.Swarms)
	}

	// fleet.MaxSwarms rules of listed swarms fill the relay.
	for i := 1; i < fleet.MaxSwarms; i++ {
		_, id := swarm(i)
		if err := f.svc.Assign(ctx, id, id1); err != nil {
			t.Fatal(err)
		}
	}
	if _, id := swarm(fleet.MaxSwarms); !errors.Is(f.svc.Assign(ctx, id, id1), fleet.ErrFull) {
		t.Error("assigning past fleet.MaxSwarms")
	}
	if err := f.svc.Unassign(ctx, s0, id1); err != nil {
		t.Fatal(err)
	}
	if err := f.svc.Unassign(ctx, s0, id1); err != nil {
		t.Fatal(err)
	}
	r = f.report(t, false)
	if got := r.Relays[0].Swarms; len(got) != fleet.MaxSwarms-1 || slices.Contains(got, s0) {
		t.Errorf("swarms %v after unassigning %s", got, s0)
	}
	// The relay's own cap fills it too.
	f.mu.Lock()
	r1.maxRules = len(r1.rules)
	f.mu.Unlock()
	if !errors.Is(f.svc.Assign(ctx, s0, id1), fleet.ErrFull) {
		t.Error("assigning past the relay's rules")
	}
}

func TestSvcRetriesClosedConnectionsAndTimesOut(t *testing.T) {
	f := newSvcFixture(t, nil)
	r1 := f.relay(t, "r1", "203.0.113.1", "10.42.1.0")
	f.started(r1)
	r1.metrics = &metricsv1.Metrics{}
	netKey := []byte{0xee, 1}
	root, err := proto.Marshal(&certificate.CertificateBody{Key: netKey})
	if err != nil {
		t.Fatal(err)
	}
	f.mu.Lock()
	f.home.networks = []*networkv1.Network{{Id: 7, ServerConfig: &networkv1.ServerConfig{Name: "fleet"}, Certificate: &certificate.Certificate{Body: root}}}
	f.mu.Unlock()
	ctx := context.Background()
	f.report(t, true)
	// Closing the cached home and relay clients transparently reconnects on
	// the next Report (home) and Assign (relay).
	f.svc.home.Close()
	if _, err := f.svc.Report(ctx, f.nodes, true); err != nil {
		t.Fatalf("Report after closed home: %v", err)
	}
	f.svc.relays["r1"].c.Close()
	id1 := f.nodes[0].ID
	s0 := fleet.SwarmID(swarmIDs.EncodeToString([]byte("swarm-retry")))
	if err := f.svc.Assign(ctx, s0, id1); err != nil {
		t.Fatalf("Assign after closed relay: %v", err)
	}

	// Unlock and atHome honor s.o.Timeout instead of blocking indefinitely.
	f.svc.o.Timeout = 50 * time.Millisecond
	f.svc.o.Dial = func(ctx context.Context, _ string) (*apis.FrontendClient, error) {
		<-ctx.Done()
		return nil, ctx.Err()
	}
	f.svc.home.Close()
	f.svc.home = nil
	if err := f.svc.Unlock(ctx, f.nodes[0]); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("Unlock err = %v, want DeadlineExceeded", err)
	}
	if _, err := f.svc.homeDevices(ctx); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("homeDevices err = %v, want DeadlineExceeded", err)
	}
	if err := f.svc.Forget(ctx, fleet.Leftover{Name: "r1", Devices: []uint64{1}}); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("Forget err = %v, want DeadlineExceeded", err)
	}
}
