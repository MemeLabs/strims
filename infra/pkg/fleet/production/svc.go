// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package production

import (
	"context"
	"encoding/hex"
	"errors"
	"fmt"
	"maps"
	"net/netip"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
	"github.com/MemeLabs/strims/infra/pkg/svcapi"
	"github.com/MemeLabs/strims/pkg/apis"
	authv1 "github.com/MemeLabs/strims/pkg/apis/auth/v1"
	daov1errors "github.com/MemeLabs/strims/pkg/apis/dao/v1/errors"
	networkv1 "github.com/MemeLabs/strims/pkg/apis/network/v1"
	networkv1bootstrap "github.com/MemeLabs/strims/pkg/apis/network/v1/bootstrap"
	profilev1 "github.com/MemeLabs/strims/pkg/apis/profile/v1"
	replicationv1 "github.com/MemeLabs/strims/pkg/apis/replication/v1"
)

// Cluster is the fleet's cluster.
type Cluster interface {
	Nodes(ctx context.Context) ([]kube.Node, error)
	DeleteNode(ctx context.Context, name string) error
}

// SvcOptions say how to reach the relays and sign them in.
type SvcOptions struct {
	// Fleet is Options.Fleet. The fleet's profile and its network have its
	// name, and its relays' devices the names of their nodes.
	Fleet string
	// Zone is Options.Zone. Bootstrap clients dial wss://edge.<Zone>.
	Zone string
	// Password is the fleet profile's.
	Password string
	// Home is the API URL of the home: a strims-svc of the fleet's
	// profile that holds its network's CA and pairs new relays.
	Home string
	// Port is the relays' API port; 0 is 8083.
	Port int
	// Timeout bounds a check that a relay's API answers; 0 is 5 seconds.
	Timeout time.Duration
	// Dial dials an API; nil is svcapi.Dial.
	Dial func(ctx context.Context, url string) (*apis.FrontendClient, error)
}

// Svc is the relays as strims-svc nodes in the fleet's cluster, each a
// device of the fleet's profile. A relay is admitted, and only then dialed,
// while its cluster node has the name and one of the addresses of a node
// the accounts list.
type Svc struct {
	cluster Cluster
	o       SvcOptions
	mu      sync.Mutex
	// admitted are the admitted relays' cluster nodes by name, as the last
	// Report found them.
	admitted map[string]kube.Node
	// devices are each relay's device, as its last unlock found it.
	devices map[string]uint64
	// home is a client of the home signed in to profile.
	home    *apis.FrontendClient
	profile *profilev1.Profile
}

var _ Relays = (*Svc)(nil)

// NewSvc is the relays of cluster that o describes.
func NewSvc(cluster Cluster, o SvcOptions) (*Svc, error) {
	switch {
	case !fleetName.MatchString(o.Fleet):
		return nil, fmt.Errorf("production: fleet %q isn't lower-case letters and digits, a letter first", o.Fleet)
	case o.Zone == "" || o.Password == "" || o.Home == "":
		return nil, errors.New("production: the relays need a zone, a password and a home")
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
	return &Svc{cluster: cluster, o: o, admitted: map[string]kube.Node{}, devices: map[string]uint64{}}, nil
}

func (s *Svc) prefix() string { return s.o.Fleet + "-" }

// Report reads the admitted relays: one whose pod is ready serves, and one
// whose pod isn't but whose API answers is locked. Leftovers are cluster
// nodes of the fleet's names that no listed node has, or that have none of
// its addresses, and devices of names no listed node has, or not a live
// relay's own.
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
	s.admitted = map[string]kube.Node{}
	for _, k := range knodes {
		if !strings.HasPrefix(k.Name, s.prefix()) {
			continue
		}
		n, ok := listed[k.Name]
		switch {
		case ok && slices.ContainsFunc(k.ExternalIPs, func(a netip.Addr) bool { return slices.Contains(n.IPs, a) }):
			s.admitted[k.Name] = k
		case complete && (!ok || len(n.IPs) > 0):
			leftover(k.Name).Node = true
		}
	}

	r := &Reading{}
	names := slices.Sorted(maps.Keys(s.admitted))
	reports := make([]fleet.RelayReport, len(names))
	var wg sync.WaitGroup
	for i, name := range names {
		k := s.admitted[name]
		reports[i] = fleet.RelayReport{ID: listed[name].ID, Serving: k.Ready}
		if !k.Ready && k.API.IsValid() {
			wg.Go(func() { reports[i].Locked = s.answers(ctx, k) })
		}
	}
	wg.Wait()
	r.Relays = reports

	var herr error
	if complete {
		var devices []*profilev1.Device
		devices, herr = s.homeDevices(ctx)
		for _, d := range devices {
			if !strings.HasPrefix(d.Device, s.prefix()) {
				continue
			}
			_, live := listed[d.Device]
			own, known := s.devices[d.Device]
			if !live || known && d.Id != own {
				l := leftover(d.Device)
				l.Devices = append(l.Devices, d.Id)
			}
		}
	}
	for _, name := range slices.Sorted(maps.Keys(left)) {
		r.Leftovers = append(r.Leftovers, *left[name])
	}
	return r, herr
}

func (s *Svc) url(api netip.Addr) string {
	return fmt.Sprintf("ws://%s/api", netip.AddrPortFrom(api, uint16(s.o.Port)))
}

// answers is whether k's API answers.
func (s *Svc) answers(ctx context.Context, k kube.Node) bool {
	ctx, cancel := context.WithTimeout(ctx, s.o.Timeout)
	defer cancel()
	c, err := s.o.Dial(ctx, s.url(k.API))
	if err != nil {
		return false
	}
	c.Close()
	return true
}

func (s *Svc) signIn() *authv1.SignInRequest {
	return &authv1.SignInRequest{Credentials: &authv1.SignInRequest_Password_{
		Password: &authv1.SignInRequest_Password{Name: s.o.Fleet, Password: s.o.Password},
	}}
}

// Unlock signs node's relay in to the fleet's profile, which pairs it if
// its store lacks the profile. A pairing token carries the profile's key:
// each goes to one relay, over the cluster's network, and never into an
// error or a log.
func (s *Svc) Unlock(ctx context.Context, node Node) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	k, ok := s.admitted[node.Name]
	if !ok || !k.API.IsValid() {
		return fmt.Errorf("production: no relay of %s is admitted: %w", node.Name, cloud.ErrNotFound)
	}
	delete(s.devices, node.Name)
	relay, err := s.o.Dial(ctx, s.url(k.API))
	if err != nil {
		return fmt.Errorf("production: %s: %w", node.Name, err)
	}
	defer relay.Close()
	req := s.signIn()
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
		return fmt.Errorf("production: signing %s in: %w", node.Name, err)
	}
	devices := &profilev1.ListDevicesResponse{}
	if err := relay.Profile.ListDevices(ctx, &profilev1.ListDevicesRequest{}, devices); err != nil {
		return fmt.Errorf("production: %s's device: %w", node.Name, err)
	}
	if id := devices.GetCurrentDevice().GetId(); id != 0 {
		s.devices[node.Name] = id
	}
	return nil
}

// Forget deletes l's devices at the home and its cluster node.
func (s *Svc) Forget(ctx context.Context, l fleet.Leftover) error {
	if !strings.HasPrefix(l.Name, s.prefix()) {
		return fmt.Errorf("production: %s isn't a name of the fleet's", l.Name)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	var errs []error
	if len(l.Devices) > 0 {
		errs = append(errs, s.atHome(ctx, func(home *apis.FrontendClient) error {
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

// Assign and Unassign wait on the relays' autoseed rules.
func (s *Svc) Assign(context.Context, fleet.SwarmID, fleet.RelayID) error {
	return errors.ErrUnsupported
}
func (s *Svc) Unassign(context.Context, fleet.SwarmID, fleet.RelayID) error {
	return errors.ErrUnsupported
}

// atHome calls f with a client of the home signed in to the fleet's
// profile, signing it up first if the home lacks it. A client f fails with
// is closed.
func (s *Svc) atHome(ctx context.Context, f func(*apis.FrontendClient) error) error {
	if s.home == nil {
		home, err := s.o.Dial(ctx, s.o.Home)
		if err != nil {
			return fmt.Errorf("production: the home: %w", err)
		}
		in := &authv1.SignInResponse{}
		err = home.Auth.SignIn(ctx, s.signIn(), in)
		if svcapi.Is(err, daov1errors.ErrorCode_INVALID_CREDENTIALS) {
			up := &authv1.SignUpResponse{}
			err = home.Auth.SignUp(ctx, &authv1.SignUpRequest{Name: s.o.Fleet, Password: s.o.Password}, up)
			in.Profile = up.Profile
		}
		if err != nil {
			home.Close()
			return fmt.Errorf("production: signing in at the home: %w", err)
		}
		s.home, s.profile = home, in.Profile
	}
	if err := f(s.home); err != nil {
		s.home.Close()
		s.home, s.profile = nil, nil
		return fmt.Errorf("production: the home: %w", err)
	}
	return nil
}

// homeDevices are the fleet profile's devices.
func (s *Svc) homeDevices(ctx context.Context) ([]*profilev1.Device, error) {
	res := &profilev1.ListDevicesResponse{}
	err := s.atHome(ctx, func(home *apis.FrontendClient) error {
		return home.Profile.ListDevices(ctx, &profilev1.ListDevicesRequest{}, res)
	})
	return res.Devices, err
}

// pairingToken is a new token from the home, which first makes sure the
// profile has its network and a bootstrap client of the relays.
func (s *Svc) pairingToken(ctx context.Context) (*authv1.PairingToken, error) {
	var token *authv1.PairingToken
	err := s.atHome(ctx, func(home *apis.FrontendClient) error {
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
		if n.GetServerConfig().GetName() == s.o.Fleet {
			return n.Id, nil
		}
	}
	created := &networkv1.CreateServerResponse{}
	if err := home.Network.CreateServer(ctx, &networkv1.CreateServerRequest{Name: s.o.Fleet}, created); err != nil {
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
	url := "wss://edge." + s.o.Zone + "/" + hex.EncodeToString(key)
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
