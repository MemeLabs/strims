// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud_test

import (
	"math"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/snapshots"
)

func usd(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }

func near(a, b float64) bool { return math.Abs(a-b) < 1e-6 }

// jan is the start of a 31-day billing month.
var jan = time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC)

// TestBillMatchesMonthlyCost runs every snapshot offer for a Month at no and
// at full load: a bill then owes what MonthlyCost says, the node alone in
// its pool taking all of the pool's own allowance as headroom.
func TestBillMatchesMonthlyCost(t *testing.T) {
	s, err := snapshots.Latest()
	if err != nil {
		t.Fatal(err)
	}
	var n int
	for _, a := range s.Accounts {
		plans := map[string]cloud.Plan{}
		for _, p := range a.Catalog.Plans {
			plans[p.ID] = p
		}
		for _, o := range a.Catalog.Offers {
			for _, tm := range o.Terms {
				if tm.Setup.Amount != 0 || tm.Increment > cloud.Month {
					continue
				}
				for _, l := range []cloud.Load{{}, {EgressMbps: float64(max(plans[o.Plan].NICMbps, 1000))}, {EgressMbps: 10, IPv6Only: true}} {
					l.Headroom = o.Traffic.PoolIncluded
					want, err := cloud.MonthlyCost(o, tm, l)
					if err != nil {
						t.Fatal(err)
					}
					b := cloud.NewBill()
					if err := b.Start("n", o, tm, !l.IPv6Only, jan); err != nil {
						t.Fatal(err)
					}
					if err := b.Egress("n", uint64(l.EgressMbps*1e6/8*cloud.Month.Seconds()), jan.Add(time.Hour)); err != nil {
						t.Fatal(err)
					}
					got := b.Charges(jan.Add(cloud.Month)).Total()
					if got.Currency != want.Currency || !near(got.Amount, want.Amount) {
						t.Errorf("%s %s at %s on %s under %+v: bill %v, MonthlyCost %v", a.Name, o.Plan, o.Location, tm.Name, l, got, want)
					}
					n++
				}
			}
		}
	}
	if n == 0 {
		t.Fatal("no offers")
	}
}

func TestBill(t *testing.T) {
	hourly := cloud.Term{Name: "hourly", Rate: usd(0.01), Increment: time.Hour, Commitment: time.Hour, Cap: &cloud.Money{Amount: 5, Currency: "USD"}}
	monthly := cloud.Term{Name: "monthly", Rate: usd(30), Increment: cloud.Month, Commitment: cloud.Month}
	metal := cloud.Term{Name: "metal", Rate: usd(40), Increment: cloud.Month, Commitment: 12 * cloud.Month, Setup: usd(100)}
	noticed := cloud.Term{Name: "noticed", Rate: usd(40), Increment: cloud.Month, Notice: 7 * 24 * time.Hour}
	ipv4 := usd(0.62)
	pooled := cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, Included: 1e12, Prorated: true, OveragePerGB: usd(0.01)}
	perNode := cloud.Traffic{Metered: true, Pool: cloud.PoolNode, Included: 1e12, OveragePerGB: usd(0.001)}
	freeTier := cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, PoolIncluded: 1e12, OveragePerGB: usd(0.01)}

	type node struct {
		o        cloud.Offer
		t        cloud.Term
		from, to time.Time
		egress   uint64
		noIPv4   bool
	}
	for _, tc := range []struct {
		name  string
		nodes []node
		at    time.Time
		want  cloud.Charges
	}{
		{"hourly across a month's end", []node{{t: hourly, from: jan.Add(-2 * time.Hour), to: jan.Add(24 * time.Hour)}}, jan.AddDate(0, 1, 0),
			cloud.Charges{Compute: 0.26}},
		{"hourly capped", []node{{t: hourly, from: jan}}, jan.AddDate(0, 1, 0), cloud.Charges{Compute: 5}},
		{"hourly running owes its started hours", []node{{t: hourly, from: jan}}, jan.Add(150 * time.Minute), cloud.Charges{Compute: 0.03}},
		{"monthly stopped in its first increment", []node{{t: monthly, from: jan, to: jan.Add(24 * time.Hour)}}, jan.AddDate(0, 2, 0), cloud.Charges{Compute: 30}},
		{"monthly into its second increment", []node{{t: monthly, from: jan, to: jan.Add(cloud.Month + time.Hour)}}, jan.AddDate(0, 2, 0), cloud.Charges{Compute: 60}},
		{"metal owes its commitment and setup", []node{{t: metal, from: jan, to: jan.Add(24 * time.Hour)}}, jan.AddDate(0, 0, 2), cloud.Charges{Compute: 480, Setup: 100}},
		{"notice past the increment's end", []node{{t: noticed, from: jan, to: jan.Add(cloud.Month - 24*time.Hour)}}, jan.AddDate(0, 2, 0), cloud.Charges{Compute: 80}},
		{"notice within the increment", []node{{t: noticed, from: jan, to: jan.Add(cloud.Month - 8*24*time.Hour)}}, jan.AddDate(0, 2, 0), cloud.Charges{Compute: 40}},
		{"ipv4 half a month", []node{{o: cloud.Offer{IPv4: &ipv4}, t: hourly, from: jan, to: jan.Add(cloud.Month / 2)}}, jan.AddDate(0, 1, 0),
			cloud.Charges{Compute: 3.65, IPv4: 0.31}},
		{"ipv4 capped in a long month", []node{{o: cloud.Offer{IPv4: &ipv4}, t: monthly, from: jan}}, jan.AddDate(0, 1, 0), cloud.Charges{Compute: 60, IPv4: 0.62}},
		{"ipv6 only", []node{{o: cloud.Offer{IPv4: &ipv4}, t: monthly, from: jan, noIPv4: true}}, jan.Add(time.Hour), cloud.Charges{Compute: 30}},
		{"account pool, prorated", []node{
			{o: cloud.Offer{Traffic: pooled}, t: monthly, from: jan, egress: 2e12},
			{o: cloud.Offer{Traffic: pooled}, t: monthly, from: jan, to: jan.Add(cloud.Month / 2)},
		}, jan.Add(cloud.Month), cloud.Charges{Compute: 60, Traffic: 5}},
		{"node pools", []node{
			{o: cloud.Offer{Traffic: perNode}, t: monthly, from: jan, egress: 2e12},
			{o: cloud.Offer{Traffic: perNode}, t: monthly, from: jan},
		}, jan.Add(cloud.Month), cloud.Charges{Compute: 60, Traffic: 1}},
		{"account allowance once a month", []node{
			{o: cloud.Offer{Traffic: freeTier}, t: monthly, from: jan, egress: 3e12},
			{o: cloud.Offer{Traffic: freeTier}, t: monthly, from: jan},
		}, jan.Add(cloud.Month), cloud.Charges{Compute: 60, Traffic: 20}},
	} {
		b := cloud.NewBill()
		for i, n := range tc.nodes {
			id := string(rune('a' + i))
			if err := b.Start(id, n.o, n.t, !n.noIPv4, n.from); err != nil {
				t.Fatal(err)
			}
			if n.egress > 0 {
				b.Egress(id, n.egress, n.from.Add(time.Hour))
			}
			if !n.to.IsZero() {
				b.Stop(id, n.to)
			}
		}
		got := b.Charges(tc.at)
		if got.Currency != "USD" || !near(got.Compute, tc.want.Compute) || !near(got.Setup, tc.want.Setup) || !near(got.IPv4, tc.want.IPv4) || !near(got.Traffic, tc.want.Traffic) {
			t.Errorf("%s: charges %+v, want %+v", tc.name, got, tc.want)
		}
	}
}

func TestBillAccrued(t *testing.T) {
	hourly := cloud.Term{Name: "hourly", Rate: usd(0.01), Increment: time.Hour, Commitment: time.Hour, Cap: &cloud.Money{Amount: 5, Currency: "USD"}}
	monthly := cloud.Term{Name: "monthly", Rate: usd(30), Increment: cloud.Month, Commitment: cloud.Month}
	noticed := cloud.Term{Name: "noticed", Rate: usd(73), Increment: cloud.Month, Commitment: cloud.Month, Notice: 24 * time.Hour}
	day := 24 * time.Hour
	for _, tc := range []struct {
		name    string
		t       cloud.Term
		to, at  time.Duration
		accrued float64
		charges float64
	}{
		{"hourly mid-hour", hourly, 0, 90 * time.Minute, 0.015, 0.02},
		{"hourly capped", hourly, 0, 600 * time.Hour, 5, 5},
		{"monthly ten days in", monthly, 0, 10 * day, 30 * 240.0 / 730, 30},
		{"monthly stopped before", monthly, day, 40 * day, 30, 30},
		{"cancelled within its notice", noticed, 20 * day, 25 * day, 73 * 600.0 / 730, 73},
		{"cancelled past its notice", noticed, cloud.Month - 2*time.Hour, cloud.Month - time.Hour, 73 * 729.0 / 730, 146},
	} {
		b := cloud.NewBill()
		if err := b.Start("n", cloud.Offer{}, tc.t, false, jan); err != nil {
			t.Fatal(err)
		}
		if tc.to > 0 {
			b.Stop("n", jan.Add(tc.to))
		}
		at := jan.Add(tc.at)
		if got := b.Accrued(at); got.Currency != "USD" || !near(got.Compute, tc.accrued) {
			t.Errorf("%s: accrued %+v, want compute %v", tc.name, got, tc.accrued)
		}
		if got, err := b.NodeAccrued("n", at); err != nil || !near(got.Compute, tc.accrued) {
			t.Errorf("%s: node accrued %+v, %v; want compute %v", tc.name, got, err, tc.accrued)
		}
		if got := b.Charges(at); !near(got.Compute, tc.charges) {
			t.Errorf("%s: charges %+v, want compute %v", tc.name, got, tc.charges)
		}
	}
}

func TestBillKeepAndPaidThrough(t *testing.T) {
	hourly := cloud.Term{Name: "hourly", Rate: usd(0.01), Increment: time.Hour, Cap: &cloud.Money{Amount: 5, Currency: "USD"}}
	monthly := cloud.Term{Name: "monthly", Rate: usd(30), Increment: cloud.Month, Commitment: cloud.Month}
	b := cloud.NewBill()
	b.Start("h", cloud.Offer{}, hourly, true, jan)
	b.Start("m", cloud.Offer{}, monthly, true, jan)

	if c, _ := b.KeepCost("h", jan.Add(150*time.Minute), jan.Add(270*time.Minute)); !near(c.Compute, 0.02) {
		t.Errorf("hourly keep = %+v", c)
	}
	if c, _ := b.KeepCost("m", jan.Add(time.Hour), jan.Add(100*time.Hour)); !near(c.Compute, 0) {
		t.Errorf("committed keep = %+v", c)
	}
	if c, _ := b.KeepCost("m", jan.Add(time.Hour), jan.Add(cloud.Month+time.Hour)); !near(c.Compute, 30) {
		t.Errorf("keep into the next increment = %+v", c)
	}
	if p, _ := b.PaidThrough("h", jan.Add(150*time.Minute)); !p.Equal(jan.Add(3 * time.Hour)) {
		t.Errorf("hourly paid through %v", p)
	}
	if p, _ := b.PaidThrough("h", jan.Add(600*time.Hour)); !p.Equal(jan.AddDate(0, 1, 0)) {
		t.Errorf("capped paid through %v", p)
	}
	if p, _ := b.PaidThrough("m", jan.Add(time.Hour)); !p.Equal(jan.Add(cloud.Month)) {
		t.Errorf("monthly paid through %v", p)
	}
	b.Stop("h", jan.Add(150*time.Minute))
	if p, _ := b.PaidThrough("h", jan.Add(200*time.Hour)); !p.Equal(jan.Add(3 * time.Hour)) {
		t.Errorf("stopped hourly paid through %v", p)
	}

	eur := cloud.Term{Name: "eur", Rate: cloud.Money{Amount: 1, Currency: "EUR"}, Increment: time.Hour}
	if err := b.Start("e", cloud.Offer{}, eur, true, jan); err == nil {
		t.Error("a bill took two currencies")
	}
}

// TestBillUsage reports a month's pools with the allowance accrued through
// now, the month's egress alone, and the nodes billed in it.
func TestBillUsage(t *testing.T) {
	monthly := cloud.Term{Name: "monthly", Rate: usd(30), Increment: cloud.Month, Commitment: cloud.Month}
	pooled := cloud.Offer{Traffic: cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, Included: 730e9, Prorated: true, OveragePerGB: usd(0.01)}}
	perNode := cloud.Offer{Traffic: cloud.Traffic{Metered: true, Pool: cloud.PoolNode, Included: 1e12, OveragePerGB: usd(0.001)}}
	day := 24 * time.Hour
	b := cloud.NewBill()
	for _, n := range []struct {
		id       string
		o        cloud.Offer
		from, to time.Time
		egress   uint64
	}{
		{"a", pooled, jan, time.Time{}, 2e11},
		{"b", pooled, jan.Add(-20 * day), jan.Add(5 * day), 0},
		{"c", perNode, jan, time.Time{}, 3e11},
		{"gone", perNode, jan.Add(-20 * day), jan.Add(-10 * day), 0},
	} {
		if err := b.Start(n.id, n.o, monthly, false, n.from); err != nil {
			t.Fatal(err)
		}
		if n.egress > 0 {
			b.Egress(n.id, n.egress, n.from.Add(time.Hour))
		}
		if !n.to.IsZero() {
			b.Stop(n.id, n.to)
		}
	}
	b.Egress("b", 5e11, jan.Add(-time.Hour))
	pools, nodes := b.Usage(jan.Add(10 * day))
	want := []cloud.TrafficPool{
		// 1 GB an hour accrues over a's 240 hours and b's 120 this month.
		{Scope: cloud.PoolAccount, Included: 360e9, Used: 2e11, OveragePerGB: usd(0.01)},
		{Scope: cloud.PoolNode, Node: "c", Included: 1e12, Used: 3e11, OveragePerGB: usd(0.001)},
	}
	if len(pools) != len(want) {
		t.Fatalf("pools %+v, want %+v", pools, want)
	}
	for i := range want {
		if pools[i] != want[i] {
			t.Errorf("pool %d: %+v, want %+v", i, pools[i], want[i])
		}
	}
	wantNodes := []cloud.NodeUsage{{Node: "a", EgressBytes: 2e11}, {Node: "b"}, {Node: "c", EgressBytes: 3e11}}
	if len(nodes) != len(wantNodes) {
		t.Fatalf("nodes %+v, want %+v", nodes, wantNodes)
	}
	for i := range wantNodes {
		if nodes[i] != wantNodes[i] {
			t.Errorf("node %d: %+v, want %+v", i, nodes[i], wantNodes[i])
		}
	}
	free := cloud.NewBill()
	if err := free.Start("f", cloud.Offer{Traffic: cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, PoolIncluded: 1e13, OveragePerGB: usd(0.0085)}}, monthly, false, jan); err != nil {
		t.Fatal(err)
	}
	if pools, _ := free.Usage(jan.Add(day)); len(pools) != 1 || pools[0].Included != 1e13 {
		t.Errorf("free tier pools %+v, want its whole allowance from the start", pools)
	}
}
