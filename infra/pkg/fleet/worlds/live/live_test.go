// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package live

import (
	"context"
	"errors"
	"maps"
	"math/rand/v2"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53/route53test"
)

const zone = "relay.example.com"

// relays are relays that report what they're told to. An unlock clears
// Locked and a forget drops the leftover.
type relays struct {
	reports   map[fleet.RelayID]fleet.RelayReport
	swarms    []fleet.SwarmReport
	leftovers []fleet.Leftover
	err       error
	// nodes and complete are the last report's arguments.
	nodes    []Node
	complete bool
	calls    []string
}

func (r *relays) Report(_ context.Context, nodes []Node, complete bool) (*Reading, error) {
	r.nodes, r.complete = nodes, complete
	if r.err != nil {
		return nil, r.err
	}
	rd := &Reading{Relays: slices.Collect(maps.Values(r.reports)), Swarms: r.swarms}
	if complete {
		rd.Leftovers = r.leftovers
	}
	return rd, nil
}

func (r *relays) Unlock(_ context.Context, n Node) error {
	r.calls = append(r.calls, "unlock "+n.Name)
	if rep, ok := r.reports[n.ID]; ok {
		rep.Locked = false
		r.reports[n.ID] = rep
	}
	return nil
}

func (r *relays) Forget(_ context.Context, l fleet.Leftover) error {
	r.calls = append(r.calls, "forget "+l.Name)
	r.leftovers = slices.DeleteFunc(r.leftovers, func(o fleet.Leftover) bool { return o.Name == l.Name })
	return nil
}

func (r *relays) Assign(context.Context, fleet.SwarmID, fleet.RelayID) error   { return nil }
func (r *relays) Unassign(context.Context, fleet.SwarmID, fleet.RelayID) error { return nil }

var errList = errors.New("listing failed")

// failing is an account whose listing fails while fail. It keeps the specs
// of its creates. Its nodes named in unbooted are Unbooted until a create
// of their name.
type failing struct {
	cloud.Provider
	fail     bool
	specs    []cloud.NodeSpec
	unbooted map[string]bool
}

func (f *failing) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	f.specs = append(f.specs, spec)
	delete(f.unbooted, spec.Name)
	return f.Provider.Create(ctx, spec)
}

func (f *failing) mark(n *cloud.Node) *cloud.Node {
	if n == nil || !f.unbooted[n.Name] {
		return n
	}
	c := *n
	c.Unbooted = true
	return &c
}

func (f *failing) Get(ctx context.Context, id string) (*cloud.Node, error) {
	n, err := f.Provider.Get(ctx, id)
	return f.mark(n), err
}

func (f *failing) List(ctx context.Context) ([]*cloud.Node, error) {
	if f.fail {
		return nil, errList
	}
	ns, err := f.Provider.List(ctx)
	for i, n := range ns {
		ns[i] = f.mark(n)
	}
	return ns, err
}

type fixture struct {
	a, b   *cloudtest.Fake
	fa     *failing
	api    *route53test.Fake
	relays *relays
	now    time.Time
	w      *World
	// outsiders are a's nodes that aren't the fleet's: the k3s server, a
	// node with the prefix the cloud package didn't make, one it made
	// without the prefix, and another env's relay.
	outsiders []string
}

func setup(t *testing.T) *fixture {
	t.Helper()
	f := &fixture{
		a: cloudtest.NewFake("a"), b: cloudtest.NewFake("b"), api: route53test.NewFake("Z1"),
		relays: &relays{reports: map[fleet.RelayID]fleet.RelayReport{}}, now: time.Date(2026, 12, 12, 0, 0, 0, 0, time.UTC),
	}
	f.fa = &failing{Provider: f.a}
	k3s := f.a.AddUnmanaged(cloud.Node{Name: "ovh-vin-1", Location: "ewr", Plan: "small", State: cloud.StateRunning})
	tofu := f.a.AddUnmanaged(cloud.Node{Name: "relay-dev-tofu", Location: "fra", Plan: "small", State: cloud.StateRunning})
	ct, err := f.a.Create(context.Background(), cloud.NodeSpec{Name: "cloudtest-lifecycle", Location: "fra", Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	prod, err := f.a.Create(context.Background(), cloud.NodeSpec{Name: "relay-prod-n1", Location: "fra", Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	f.outsiders = []string{k3s.ID, tofu.ID, ct.ID, prod.ID}
	f.w, err = New(&cloud.Providers{List: []cloud.Provider{f.fa, f.b}}, f.api, f.relays, Options{
		Env: "dev", ZoneID: "Z1", Zone: zone, Price: cloud.Money{Amount: 0.01, Currency: "USD"},
		Now: func() time.Time { return f.now }, Rand: rand.New(rand.NewPCG(1, 2)),
		Boot: Boot{UserData: "node-name: @NODE_NAME@\n", SSHKeys: []string{"ssh-ed25519 AAAA op"}, Labels: map[string]string{"strims-role": "relay"}},
	})
	if err != nil {
		t.Fatal(err)
	}
	return f
}

func (f *fixture) create(t *testing.T, account, name, location string) fleet.RelayID {
	t.Helper()
	n, err := f.w.Accounts().Get(account).Create(context.Background(), cloud.NodeSpec{Name: name, Location: location, Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	return fleet.RelayID{Account: account, Node: n.ID}
}

func (f *fixture) refresh(t *testing.T) *fleet.Telemetry {
	t.Helper()
	if err := f.w.Refresh(context.Background()); err != nil {
		t.Fatal(err)
	}
	return f.w.Telemetry()
}

func (f *fixture) route(t *testing.T, routed map[fleet.RelayID]bool) {
	t.Helper()
	failed, err := f.w.DNS().SetRouted(context.Background(), routed)
	if err != nil || failed != nil {
		t.Fatalf("SetRouted = %v, %v", failed, err)
	}
}

// checkOutsiders fails unless a still holds the outsiders.
func (f *fixture) checkOutsiders(t *testing.T) {
	t.Helper()
	ns, _ := f.a.List(context.Background())
	for _, id := range f.outsiders {
		if !slices.ContainsFunc(ns, func(n *cloud.Node) bool { return n.ID == id }) {
			t.Errorf("outsider %s is gone", id)
		}
	}
}

func ids(rs []fleet.RelayReport) []fleet.RelayID {
	var out []fleet.RelayID
	for _, r := range rs {
		out = append(out, r.ID)
	}
	return out
}

func TestScopedAccounts(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	p := f.w.Accounts().Get("a")
	n, err := p.Create(ctx, cloud.NodeSpec{Name: "n1", Location: "fra", Plan: "small"})
	if err != nil || n.Name != "n1" {
		t.Fatalf("Create = %+v, %v; want n1", n, err)
	}
	if v, err := f.a.Get(ctx, n.ID); err != nil || v.Name != "relay-dev-n1" {
		t.Errorf("the vendor's node = %+v, %v; want relay-dev-n1", v, err)
	}
	if again, err := p.Create(ctx, cloud.NodeSpec{Name: "n1", Location: "fra", Plan: "small"}); !errors.Is(err, cloud.ErrExists) || again == nil || again.Name != "n1" {
		t.Errorf("Create again = %+v, %v; want n1 with ErrExists", again, err)
	}
	ns, err := p.List(ctx)
	if err != nil || len(ns) != 1 || ns[0].ID != n.ID || ns[0].Name != "n1" {
		t.Errorf("List = %v, %v; want n1 alone", ns, err)
	}
	for _, id := range f.outsiders {
		if _, err := p.Get(ctx, id); !errors.Is(err, cloud.ErrNotFound) {
			t.Errorf("Get(%s) = %v, want ErrNotFound", id, err)
		}
		if err := p.Delete(ctx, id); !errors.Is(err, cloud.ErrNotFound) {
			t.Errorf("Delete(%s) = %v, want ErrNotFound", id, err)
		}
		if _, err := p.SetLabels(ctx, id, map[string]string{"x": "y"}); !errors.Is(err, cloud.ErrNotFound) {
			t.Errorf("SetLabels(%s) = %v, want ErrNotFound", id, err)
		}
	}
	f.checkOutsiders(t)
	if err := p.Delete(ctx, n.ID); err != nil {
		t.Errorf("Delete(n1) = %v", err)
	}
}

func TestBuysBoot(t *testing.T) {
	f := setup(t)
	spec := cloud.NodeSpec{Name: "n1", Location: "fra", Plan: "small", SSHKeys: []string{"k2"}, Labels: map[string]string{"x": "y", "strims-role": "other"}}
	if _, err := f.w.Accounts().Get("a").Create(context.Background(), spec); err != nil {
		t.Fatal(err)
	}
	got := f.fa.specs[len(f.fa.specs)-1]
	if string(got.UserData) != "node-name: n1\n" || !slices.Equal(got.SSHKeys, []string{"ssh-ed25519 AAAA op", "k2"}) ||
		!maps.Equal(got.Labels, map[string]string{"x": "y", "strims-role": "other"}) {
		t.Errorf("the vendor's spec %+v", got)
	}
	if spec.Labels["strims-role"] != "other" || len(spec.SSHKeys) != 1 {
		t.Errorf("the caller's spec changed: %+v", spec)
	}
	// The last's vendor name is too long for a DNS label.
	for _, name := range []string{"N1", "n_1", "n1-", "n5011-e868", strings.Repeat("n", 54)} {
		if _, err := f.w.Accounts().Get("a").Create(context.Background(), cloud.NodeSpec{Name: name, Location: "fra", Plan: "small"}); err == nil {
			t.Errorf("bought %q", name)
		}
	}
}

func TestUnbootedReportedNotMutated(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	p := f.w.Accounts().Get("a")
	n, err := p.Create(ctx, cloud.NodeSpec{Name: "n1", Location: "fra", Plan: "small", Term: "hourly"})
	if err != nil {
		t.Fatal(err)
	}
	f.fa.unbooted = map[string]bool{"relay-dev-n1": true}
	f.fa.specs = nil
	// Get, List and Refresh must not call Create on an Unbooted node.
	if got, err := p.Get(ctx, n.ID); err != nil || !got.Unbooted || len(f.fa.specs) != 0 {
		t.Fatalf("Get = %+v, %v, specs %+v; want Unbooted with no Create", got, err, f.fa.specs)
	}
	if ns, err := p.List(ctx); err != nil || len(ns) != 1 || !ns[0].Unbooted || len(f.fa.specs) != 0 {
		t.Fatalf("List = %+v, %v, specs %+v; want Unbooted with no Create", ns, err, f.fa.specs)
	}
	tel := f.refresh(t)
	if len(tel.Relays) != 1 || !tel.Relays[0].Unbooted || len(f.fa.specs) != 0 {
		t.Fatalf("Refresh relays = %+v, specs %+v; want Unbooted with no Create", tel.Relays, f.fa.specs)
	}
	// Explicit Create boots it with the fleet's boot spec.
	got, err := p.Create(ctx, cloud.NodeSpec{Name: "n1", Location: "fra", Plan: "small", Term: "hourly"})
	if !errors.Is(err, cloud.ErrExists) || got == nil || got.ID != n.ID || got.Unbooted {
		t.Fatalf("Create = %+v, %v; want booted with ErrExists", got, err)
	}
	if len(f.fa.specs) != 1 || f.fa.specs[0].Name != "relay-dev-n1" || string(f.fa.specs[0].UserData) != "node-name: n1\n" {
		t.Errorf("boot specs = %+v", f.fa.specs)
	}
	// Delete of an Unbooted node must not call Create first.
	f.fa.unbooted = map[string]bool{"relay-dev-n1": true}
	f.fa.specs = nil
	if err := p.Delete(ctx, n.ID); err != nil || len(f.fa.specs) != 0 {
		t.Errorf("Delete = %v, specs %+v; want nil with no Create", err, f.fa.specs)
	}
}

func TestNewRefuses(t *testing.T) {
	for _, env := range []string{"", "Dev", "1d", "d-1", "dev-"} {
		if _, err := New(&cloud.Providers{}, route53test.NewFake("Z1"), &relays{}, Options{Env: env, ZoneID: "Z1", Zone: zone}); err == nil {
			t.Errorf("env %q taken", env)
		}
	}
}

func TestTelemetryListsNodes(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	r1 := f.create(t, "a", "n1", "fra")
	r2 := f.create(t, "b", "n2", "ewr")
	r3 := f.create(t, "a", "n3", "ewr")
	f.b.Get(ctx, r2.Node)
	f.b.Get(ctx, r2.Node)
	f.relays.reports[r2] = fleet.RelayReport{ID: r2, Serving: true, EgressMbps: 12, Swarms: []fleet.SwarmID{"s1"}}
	gone := fleet.RelayID{Account: "b", Node: "99"}
	f.relays.reports[gone] = fleet.RelayReport{ID: gone, Serving: true}
	f.relays.swarms = []fleet.SwarmReport{{ID: "s1", Relays: []fleet.RelayID{r2}}}

	tel := f.refresh(t)
	if got, want := ids(tel.Relays), []fleet.RelayID{r1, r3, r2}; !slices.Equal(got, want) {
		t.Fatalf("relays %v, want %v", got, want)
	}
	if !tel.AsOf.Equal(f.now) || len(tel.Swarms) != 1 || len(tel.Strays) != 0 {
		t.Errorf("as of %v, %d swarms, strays %v; want now, 1, none", tel.AsOf, len(tel.Swarms), tel.Strays)
	}
	for _, r := range tel.Relays {
		p := map[string]*cloudtest.Fake{"a": f.a, "b": f.b}[r.ID.Account]
		ns, _ := p.List(ctx)
		i := slices.IndexFunc(ns, func(n *cloud.Node) bool { return n.ID == r.ID.Node })
		n := ns[i]
		if r.Name != strings.TrimPrefix(n.Name, "relay-dev-") || r.Location != n.Location || r.Plan != n.Plan || r.State != n.State ||
			!r.CreatedAt.Equal(n.CreatedAt) || !r.PaidThrough.Equal(n.PaidThrough) || r.Routed {
			t.Errorf("report %+v of node %+v", r, n)
		}
	}
	if s := tel.Relays[2]; s.State != cloud.StateRunning || !s.Serving || s.EgressMbps != 12 || !slices.Equal(s.Swarms, []fleet.SwarmID{"s1"}) {
		t.Errorf("n2's report %+v, want running, serving at 12 Mbps with s1", s)
	}
	if s := tel.Relays[0]; s.State != cloud.StateProvisioning || s.Serving {
		t.Errorf("n1's report %+v, want provisioning, not serving", s)
	}
}

func TestStrays(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	r1 := f.create(t, "a", "n1", "fra")
	r2 := f.create(t, "a", "n2", "ewr")
	r3 := f.create(t, "b", "n3", "fra")
	f.route(t, map[fleet.RelayID]bool{r1: true, r2: true, r3: true})
	tel := f.refresh(t)
	for _, r := range tel.Relays {
		if !r.Routed {
			t.Errorf("%v isn't routed", r.ID)
		}
	}
	if len(tel.Strays) != 0 {
		t.Errorf("strays %v, want none", tel.Strays)
	}

	// A node deleted behind the World's back.
	if err := f.a.Delete(ctx, r2.Node); err != nil {
		t.Fatal(err)
	}
	tel = f.refresh(t)
	if got, want := tel.Strays, []fleet.RelayID{r2}; !slices.Equal(got, want) {
		t.Errorf("strays %v, want %v", got, want)
	}
	if got, want := ids(tel.Relays), []fleet.RelayID{r1, r3}; !slices.Equal(got, want) {
		t.Errorf("relays %v, want %v", got, want)
	}

	// While a's listing fails, a keeps its last nodes and makes no strays:
	// not r1, deleted, nor r4, routed since a's last listing.
	f.route(t, map[fleet.RelayID]bool{r2: false})
	if err := f.a.Delete(ctx, r1.Node); err != nil {
		t.Fatal(err)
	}
	f.fa.fail = true
	r4 := f.create(t, "a", "n4", "fra")
	f.route(t, map[fleet.RelayID]bool{r4: true})
	if err := f.w.Refresh(ctx); !errors.Is(err, errList) {
		t.Errorf("Refresh = %v, want the listing's error", err)
	}
	tel = f.w.Telemetry()
	if got, want := ids(tel.Relays), []fleet.RelayID{r1, r3}; !slices.Equal(got, want) || len(tel.Strays) != 0 {
		t.Errorf("relays %v, strays %v; want %v and none", got, tel.Strays, want)
	}
	f.fa.fail = false
	if tel = f.refresh(t); !slices.Equal(tel.Strays, []fleet.RelayID{r1}) || !slices.Contains(ids(tel.Relays), r4) {
		t.Errorf("strays %v, relays %v; want %v and n4 listed", tel.Strays, ids(tel.Relays), []fleet.RelayID{r1})
	}
	f.route(t, map[fleet.RelayID]bool{r1: false, r4: false})

	// n3's records out of place, and copies of them in place for an
	// account not configured.
	var moved int
	for i, s := range f.api.Sets {
		id := aws.ToString(s.SetIdentifier)
		if !aws.ToBool(s.MultiValueAnswer) || !strings.HasPrefix(id, "b/"+r3.Node+"/") {
			continue
		}
		c := s
		c.SetIdentifier = aws.String("zz/" + strings.SplitN(id, "/", 2)[1])
		f.api.Add(c)
		f.api.Sets[i].Name = aws.String("astray." + zone + ".")
		moved++
	}
	if moved != 2 {
		t.Fatalf("%d of n3's records moved, want its A and AAAA", moved)
	}
	// A fresh World lists the planted records.
	f.w, _ = New(&cloud.Providers{List: []cloud.Provider{f.fa, f.b}}, f.api, f.relays, Options{Env: "dev", ZoneID: "Z1", Zone: zone, Now: func() time.Time { return f.now }})
	tel = f.refresh(t)
	foreigner := fleet.RelayID{Account: "zz", Node: r3.Node}
	if got, want := tel.Strays, []fleet.RelayID{r3, foreigner}; !slices.Equal(got, want) {
		t.Errorf("strays %v, want %v", got, want)
	}
	if i := slices.Index(ids(tel.Relays), r3); i < 0 || !tel.Relays[i].Routed {
		t.Errorf("relays %+v, want n3 routed", tel.Relays)
	}
}

func TestReportsGetTheListing(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	r1 := f.create(t, "a", "n1", "fra")
	f.create(t, "b", "n2", "ewr")
	f.refresh(t)
	if !f.relays.complete || len(f.relays.nodes) != 2 {
		t.Fatalf("report of %+v, complete %v", f.relays.nodes, f.relays.complete)
	}
	n, _ := f.a.Get(ctx, r1.Node)
	if got := f.relays.nodes[0]; got.ID != r1 || got.Name != "n1" || !slices.Equal(got.IPs, slices.Concat(n.IPv4, n.IPv6)) {
		t.Errorf("n1 reported as %+v", got)
	}
	f.fa.fail = true
	f.w.Refresh(ctx)
	if f.relays.complete || len(f.relays.nodes) != 2 {
		t.Errorf("with a's listing failed: report of %d nodes, complete %v", len(f.relays.nodes), f.relays.complete)
	}
}

func TestNamesLocksAndLeftovers(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	r1 := f.create(t, "a", "n1", "fra")
	r2 := f.create(t, "b", "n2", "ewr")
	f.relays.reports[r1] = fleet.RelayReport{ID: r1, Locked: true}
	gone := types.ResourceRecordSet{Name: aws.String("gone." + zone), Type: types.RRTypeA, TTL: aws.Int64(300), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.1")}}}
	f.api.Add(gone)
	f.relays.leftovers = []fleet.Leftover{{Name: "gone", Devices: []uint64{7}}, {Name: "old", Node: true}}

	tel := f.refresh(t)
	if r := tel.Relays[0]; r.ID != r1 || !r.Locked || r.Named {
		t.Errorf("n1 %+v, want locked and unnamed", r)
	}
	want := []fleet.Leftover{{Name: "gone", Devices: []uint64{7}, Records: true}, {Name: "old", Node: true}}
	if !reflect.DeepEqual(tel.Leftovers, want) {
		t.Errorf("leftovers %+v, want %+v", tel.Leftovers, want)
	}
	missing := fleet.RelayID{Account: "a", Node: "99"}
	failed, err := f.w.SetNamed(ctx, []fleet.RelayID{r1, r2, missing})
	if err != nil || len(failed) != 1 || !errors.Is(failed[missing], cloud.ErrNotFound) {
		t.Fatalf("SetNamed = %v, %v", failed, err)
	}
	if err := f.w.Unlock(ctx, r1); err != nil {
		t.Fatal(err)
	}
	if err := f.w.Unlock(ctx, missing); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("unlocking an unlisted relay: %v", err)
	}
	for _, l := range tel.Leftovers {
		if err := f.w.Forget(ctx, l); err != nil {
			t.Fatal(err)
		}
	}
	if err := f.w.Forget(ctx, fleet.Leftover{Name: "n5011-e868", Records: true}); err == nil {
		t.Error("forgot a group's name")
	}
	if want := []string{"unlock n1", "forget gone", "forget old"}; !slices.Equal(f.relays.calls, want) {
		t.Errorf("calls %q, want %q", f.relays.calls, want)
	}
	tel = f.refresh(t)
	for _, r := range tel.Relays {
		if !r.Named || r.Locked {
			t.Errorf("%+v, want named and unlocked", r)
		}
	}
	if len(tel.Leftovers) != 0 {
		t.Errorf("leftovers %+v after forgetting", tel.Leftovers)
	}
	n, _ := f.a.Get(ctx, r1.Node)
	if got := f.api.Answer("n1."+zone, types.RRTypeA, 0, 0); !slices.Equal(got, []string{n.IPv4[0].String()}) {
		t.Errorf("n1 answers %v", got)
	}

	// A name planted while a's listing fails is no leftover until a lists.
	f.api.Add(gone)
	f.fa.fail = true
	f.w.Refresh(ctx)
	if tel := f.w.Telemetry(); len(tel.Leftovers) != 0 {
		t.Errorf("leftovers %+v from an incomplete listing", tel.Leftovers)
	}
	f.fa.fail = false
	if tel := f.refresh(t); len(tel.Leftovers) != 1 || tel.Leftovers[0].Name != "gone" {
		t.Errorf("leftovers %+v, want gone's records", tel.Leftovers)
	}
}

// keeper keeps and routes every relay it's shown, and buys one in Frankfurt
// when it's shown none.
type keeper struct{}

func (keeper) Name() string            { return "keeper" }
func (keeper) Interval() time.Duration { return time.Minute }

func (keeper) Step(_ context.Context, env fleet.Env) (*fleet.Desired, error) {
	d := fleet.NewDesired()
	for _, r := range env.Telemetry().Relays {
		d.Keep[r.ID], d.Routed[r.ID] = true, true
	}
	if len(d.Keep) == 0 {
		d.Buys = append(d.Buys, fleet.Buy{Account: "a", Spec: cloud.NodeSpec{Name: "buy-1", Location: "fra", Plan: "small"}})
	}
	return d, nil
}

func TestLoopOverTheWorld(t *testing.T) {
	f := setup(t)
	ctx := context.Background()
	// A stray: records of a node gone before the controller started.
	old := f.create(t, "b", "old", "ewr")
	f.route(t, map[fleet.RelayID]bool{old: true})
	if err := f.b.Delete(ctx, old.Node); err != nil {
		t.Fatal(err)
	}
	// And its device and cluster node.
	f.relays.leftovers = []fleet.Leftover{{Name: "old", Devices: []uint64{3}, Node: true}}
	cfg := reconcile.Defaults()
	cfg.DNSTTL = time.Minute
	l := &reconcile.Loop{Controller: keeper{}, Reconciler: reconcile.New(cfg)}
	step := func() {
		t.Helper()
		if err := f.w.Refresh(ctx); err != nil {
			t.Fatal(err)
		}
		if err := l.Step(ctx, f.w); err != nil {
			t.Fatal(err)
		}
		f.now = f.now.Add(time.Minute)
	}
	step()
	ns, _ := f.w.Accounts().Get("a").List(ctx)
	if len(ns) != 1 || ns[0].Name != "buy-1" {
		t.Fatalf("the fleet's nodes in a: %v, want buy-1", ns)
	}
	if v, _ := f.a.Get(ctx, ns[0].ID); v.Name != "relay-dev-buy-1" {
		t.Errorf("the vendor's name %q, want relay-dev-buy-1", v.Name)
	}
	if got := f.api.Answer(zone, types.RRTypeA, 40.71, -74.01); got != nil {
		t.Errorf("the stray answers %v", got)
	}
	id := fleet.RelayID{Account: "a", Node: ns[0].ID}
	// buy-1 runs, its relay locked.
	f.a.Get(ctx, id.Node)
	f.a.Get(ctx, id.Node)
	f.relays.reports[id] = fleet.RelayReport{ID: id, Locked: true}
	step()
	if want := []string{"forget old", "unlock buy-1"}; !slices.Equal(f.relays.calls, want) {
		t.Errorf("calls %q, want %q", f.relays.calls, want)
	}
	f.relays.reports[id] = fleet.RelayReport{ID: id, Serving: true}
	step()
	n, _ := f.a.Get(ctx, id.Node)
	if got, want := f.api.Answer(zone, types.RRTypeA, 50.11, 8.68), []string{n.IPv4[0].String()}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt's answer %v, want %v", got, want)
	}
	if got, want := f.api.Answer("buy-1."+zone, types.RRTypeA, 0, 0), []string{n.IPv4[0].String()}; !slices.Equal(got, want) {
		t.Errorf("buy-1's own name answers %v, want %v", got, want)
	}
	step()
	if tel := f.w.Telemetry(); len(tel.Strays) != 0 || len(tel.Leftovers) != 0 || len(tel.Relays) != 1 || !tel.Relays[0].Routed || !tel.Relays[0].Named {
		t.Errorf("telemetry %+v, want buy-1 routed and named, and no strays or leftovers", tel)
	}
	f.checkOutsiders(t)
}
