// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package production

import (
	"context"
	"errors"
	"maps"
	"math/rand/v2"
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

// relays are relays that report what they're told to.
type relays struct {
	reports map[fleet.RelayID]fleet.RelayReport
	swarms  []fleet.SwarmReport
	err     error
}

func (r *relays) Report(context.Context) ([]fleet.RelayReport, []fleet.SwarmReport, error) {
	if r.err != nil {
		return nil, nil, r.err
	}
	return slices.Collect(maps.Values(r.reports)), r.swarms, nil
}

func (r *relays) Assign(context.Context, fleet.SwarmID, fleet.RelayID) error   { return nil }
func (r *relays) Unassign(context.Context, fleet.SwarmID, fleet.RelayID) error { return nil }

var errList = errors.New("listing failed")

// failing is an account whose listing fails while fail.
type failing struct {
	cloud.Provider
	fail bool
}

func (f *failing) List(ctx context.Context) ([]*cloud.Node, error) {
	if f.fail {
		return nil, errList
	}
	return f.Provider.List(ctx)
}

type fixture struct {
	a, b   *cloudtest.Fake
	fa     *failing
	api    *route53test.Fake
	relays *relays
	now    time.Time
	w      *World
	// outsiders are a's nodes that aren't the fleet's: the k3s server, a
	// node with the prefix the cloud package didn't make, and one it made
	// without the prefix.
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
	tofu := f.a.AddUnmanaged(cloud.Node{Name: "f1-tofu", Location: "fra", Plan: "small", State: cloud.StateRunning})
	ct, err := f.a.Create(context.Background(), cloud.NodeSpec{Name: "cloudtest-lifecycle", Location: "fra", Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	f.outsiders = []string{k3s.ID, tofu.ID, ct.ID}
	f.w, err = New(&cloud.Providers{List: []cloud.Provider{f.fa, f.b}}, f.api, f.relays, Options{
		Fleet: "f1", ZoneID: "Z1", Zone: zone, Price: cloud.Money{Amount: 0.01, Currency: "USD"},
		Now: func() time.Time { return f.now }, Rand: rand.New(rand.NewPCG(1, 2)),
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
	if v, err := f.a.Get(ctx, n.ID); err != nil || v.Name != "f1-n1" {
		t.Errorf("the vendor's node = %+v, %v; want f1-n1", v, err)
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

func TestNewRefuses(t *testing.T) {
	for _, fl := range []string{"", "F1", "1f", "f-1", "f1-"} {
		if _, err := New(&cloud.Providers{}, route53test.NewFake("Z1"), &relays{}, Options{Fleet: fl, ZoneID: "Z1", Zone: zone}); err == nil {
			t.Errorf("fleet %q taken", fl)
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
		if r.Name != strings.TrimPrefix(n.Name, "f1-") || r.Location != n.Location || r.Plan != n.Plan || r.State != n.State ||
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
		f.api.Sets[i].Name = aws.String("astray.edge." + zone + ".")
		moved++
	}
	if moved != 2 {
		t.Fatalf("%d of n3's records moved, want its A and AAAA", moved)
	}
	// A fresh World lists the planted records.
	f.w, _ = New(&cloud.Providers{List: []cloud.Provider{f.fa, f.b}}, f.api, f.relays, Options{Fleet: "f1", ZoneID: "Z1", Zone: zone, Now: func() time.Time { return f.now }})
	tel = f.refresh(t)
	foreigner := fleet.RelayID{Account: "zz", Node: r3.Node}
	if got, want := tel.Strays, []fleet.RelayID{r3, foreigner}; !slices.Equal(got, want) {
		t.Errorf("strays %v, want %v", got, want)
	}
	if i := slices.Index(ids(tel.Relays), r3); i < 0 || !tel.Relays[i].Routed {
		t.Errorf("relays %+v, want n3 routed", tel.Relays)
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
	if v, _ := f.a.Get(ctx, ns[0].ID); v.Name != "f1-buy-1" {
		t.Errorf("the vendor's name %q, want f1-buy-1", v.Name)
	}
	if got := f.api.Answer("edge."+zone, types.RRTypeA, 40.71, -74.01); got != nil {
		t.Errorf("the stray answers %v", got)
	}
	id := fleet.RelayID{Account: "a", Node: ns[0].ID}
	f.relays.reports[id] = fleet.RelayReport{ID: id, Serving: true}
	step()
	n, _ := f.a.Get(ctx, id.Node)
	if got, want := f.api.Answer("edge."+zone, types.RRTypeA, 50.11, 8.68), []string{n.IPv4[0].String()}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt's answer %v, want %v", got, want)
	}
	step()
	if tel := f.w.Telemetry(); len(tel.Strays) != 0 || len(tel.Relays) != 1 || !tel.Relays[0].Routed {
		t.Errorf("telemetry %+v, want buy-1 routed and no strays", tel)
	}
	f.checkOutsiders(t)
}
