// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package live

import (
	"bytes"
	"context"
	"fmt"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
	"github.com/MemeLabs/strims/infra/pkg/svcapi"
	"github.com/MemeLabs/strims/pkg/apis"
	authv1 "github.com/MemeLabs/strims/pkg/apis/auth/v1"
	autoseedv1 "github.com/MemeLabs/strims/pkg/apis/autoseed/v1"
	networkv1 "github.com/MemeLabs/strims/pkg/apis/network/v1"
	networkv1bootstrap "github.com/MemeLabs/strims/pkg/apis/network/v1/bootstrap"
	profilev1 "github.com/MemeLabs/strims/pkg/apis/profile/v1"
)

// freePort is a loopback port free when asked.
func freePort(t *testing.T) int {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	return l.Addr().(*net.TCPAddr).Port
}

// svcProcess runs the strims-svc at bin on db with its API at port, until
// stopped or the test ends.
func svcProcess(t *testing.T, bin, db string, port int, args ...string) (stop func()) {
	t.Helper()
	api := []string{"--db", db, "--server", fmt.Sprint("control=127.0.0.1:", port), "--serve", "api=control"}
	cmd := exec.Command(bin, append(api, args...)...)
	cmd.Stdout, cmd.Stderr = os.Stderr, os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	done := false
	stop = func() {
		if !done {
			done = true
			cmd.Process.Kill()
			cmd.Wait()
		}
	}
	t.Cleanup(stop)
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	for {
		c, err := svcapi.Dial(ctx, fmt.Sprintf("ws://127.0.0.1:%d/api", port))
		if err == nil {
			c.Close()
			return stop
		}
		if ctx.Err() != nil {
			t.Fatalf("strims-svc on %d: %v", port, err)
		}
		time.Sleep(100 * time.Millisecond)
	}
}

func signedIn(t *testing.T, ctx context.Context, url string) *apis.FrontendClient {
	t.Helper()
	c, err := svcapi.Dial(ctx, url)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(c.Close)
	req := &authv1.SignInRequest{Credentials: &authv1.SignInRequest_Password_{Password: &authv1.SignInRequest_Password{Name: "fleet", Password: "pw"}}}
	if err := c.Auth.SignIn(ctx, req, &authv1.SignInResponse{}); err != nil {
		t.Fatal(err)
	}
	return c
}

func currentDevice(t *testing.T, ctx context.Context, c *apis.FrontendClient) *profilev1.Device {
	t.Helper()
	res := &profilev1.ListDevicesResponse{}
	if err := c.Profile.ListDevices(ctx, &profilev1.ListDevicesRequest{}, res); err != nil {
		t.Fatal(err)
	}
	return res.CurrentDevice
}

// TestSvcIntegration unlocks a relay of the strims-svc that STRIMS_SVC
// names: by pairing from a home it signs up, then by password after the
// relay restarts, which Report finds locked with its session not started.
// Between, it assigns the relay a swarm and unassigns it.
func TestSvcIntegration(t *testing.T) {
	bin := os.Getenv("STRIMS_SVC")
	if bin == "" {
		t.Skip("STRIMS_SVC names no strims-svc binary")
	}
	dir := t.TempDir()
	homePort, relayPort := freePort(t), freePort(t)
	svcProcess(t, bin, filepath.Join(dir, "home.redb"), homePort, "--device", "home")
	relay := func() func() {
		return svcProcess(t, bin, filepath.Join(dir, "relay.redb"), relayPort, "--device", "a."+zone, "--server", "public=127.0.0.1:0", "--serve", "links,hls,bootstrap=public", "--bootstrap-ws-url", "wss://"+zone)
	}
	stop := relay()

	ip := netip.MustParseAddr("203.0.113.1")
	c := &cluster{nodes: []kube.Node{{Name: "a", ExternalIPs: []netip.Addr{ip}, API: netip.MustParseAddr("127.0.0.1")}}}
	homeURL := fmt.Sprintf("ws://127.0.0.1:%d/api", homePort)
	s, err := NewSvc(c, SvcOptions{Profile: "fleet", Zone: zone, Password: "pw", Home: homeURL, Port: relayPort})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	nodes := []Node{{ID: fleet.RelayID{Account: "a", Node: "1"}, Name: "a", IPs: []netip.Addr{ip}}}
	unlock := func() {
		t.Helper()
		r, err := s.Report(ctx, nodes, true)
		if err != nil {
			t.Fatal(err)
		}
		if want := []fleet.RelayReport{{ID: nodes[0].ID, Locked: true}}; !reflect.DeepEqual(r.Relays, want) {
			t.Fatalf("relays %+v, want %+v", r.Relays, want)
		}
		if err := s.Unlock(ctx, nodes[0]); err != nil {
			t.Fatal(err)
		}
	}

	unlock()
	// Serving, the relay's metrics answer every field Report reads.
	r, err := s.Report(ctx, nodes, false)
	if err != nil {
		t.Fatal(err)
	}
	if want := []fleet.RelayReport{{ID: nodes[0].ID, Serving: true}}; !reflect.DeepEqual(r.Relays, want) || len(r.Swarms) != 0 {
		t.Errorf("serving: relays %+v, swarms %+v", r.Relays, r.Swarms)
	}
	home := signedIn(t, ctx, homeURL)
	networks := &networkv1.ListNetworksResponse{}
	if err := home.Network.List(ctx, &networkv1.ListNetworksRequest{}, networks); err != nil {
		t.Fatal(err)
	}
	if len(networks.Networks) != 1 || networks.Networks[0].GetServerConfig().GetName() != "fleet" {
		t.Errorf("the home's networks %v, want fleet's with its CA", networks.Networks)
	}
	clients := &networkv1bootstrap.ListBootstrapClientsResponse{}
	if err := home.Bootstrap.ListClients(ctx, &networkv1bootstrap.ListBootstrapClientsRequest{}, clients); err != nil {
		t.Fatal(err)
	}
	if len(clients.BootstrapClients) != 1 {
		t.Errorf("the home's bootstrap clients %v, want the zone's", clients.BootstrapClients)
	}
	relayURL := fmt.Sprintf("ws://127.0.0.1:%d/api", relayPort)
	relayAPI := signedIn(t, ctx, relayURL)

	// Assigned a swarm, the relay seeds it by a rule on the fleet's network.
	key, err := rootKey(networks.Networks[0].GetCertificate())
	if err != nil {
		t.Fatal(err)
	}
	swarm := bytes.Repeat([]byte{7}, 32)
	id := fleet.SwarmID(swarmIDs.EncodeToString(swarm))
	if err := s.Assign(ctx, id, nodes[0].ID); err != nil {
		t.Fatal(err)
	}
	rules := &autoseedv1.ListRulesResponse{}
	if err := relayAPI.Autoseed.ListRules(ctx, &autoseedv1.ListRulesRequest{}, rules); err != nil {
		t.Fatal(err)
	}
	if len(rules.Rules) != 1 || !fleetRule(rules.Rules[0], key) || !bytes.Equal(rules.Rules[0].SwarmId, swarm) {
		t.Errorf("the relay's rules %v", rules.Rules)
	}
	config := &autoseedv1.GetConfigResponse{}
	if err := relayAPI.Autoseed.GetConfig(ctx, &autoseedv1.GetConfigRequest{}, config); err != nil || !config.GetConfig().GetEnable() {
		t.Errorf("the relay's autoseed %v, %v", config.GetConfig(), err)
	}
	if err := s.Unassign(ctx, id, nodes[0].ID); err != nil {
		t.Fatal(err)
	}
	if err := relayAPI.Autoseed.ListRules(ctx, &autoseedv1.ListRulesRequest{}, rules); err != nil || len(rules.Rules) != 0 {
		t.Errorf("after unassigning, the relay's rules %v, %v", rules.Rules, err)
	}

	first := currentDevice(t, ctx, relayAPI)
	if first.GetDevice() != "a."+zone {
		t.Errorf("the relay's device %v, want a.%s", first, zone)
	}

	stop()
	relay()
	unlock()
	if r, err := s.Report(ctx, nodes, false); err != nil || !r.Relays[0].Serving {
		t.Errorf("unlocked after the restart: %+v, %v", r, err)
	}
	if d := currentDevice(t, ctx, signedIn(t, ctx, relayURL)); d.GetId() != first.GetId() {
		t.Errorf("after a restart the relay's device %v, want %v", d, first)
	}
	if err := s.Forget(ctx, fleet.Leftover{Name: "a", Devices: []uint64{first.GetId()}, Node: true}); err != nil {
		t.Fatal(err)
	}
	if len(c.nodes) != 0 {
		t.Errorf("cluster nodes %v after forgetting a", c.nodes)
	}
}
