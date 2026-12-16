// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package oci reads an Oracle Cloud Infrastructure account's market: its
// subscribed regions' flex VM shapes, their prices and its compute limits.
// It has no nodes yet, so it registers no driver.
package oci

import (
	"context"
	"crypto/rsa"
	"errors"
	"fmt"
	"math"
	"net/http"
	"slices"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

// Config is an account's API key and where its nodes go.
type Config struct {
	cloud.Common `yaml:",inline"`
	Tenancy      string `yaml:"tenancy"`
	// User and Fingerprint name the API key.
	User        string `yaml:"user"`
	Fingerprint string `yaml:"fingerprint"`
	// Region is the home region.
	Region      string `yaml:"region"`
	Compartment string `yaml:"compartment"`
	// PrivateKey is the API key's PEM.
	PrivateKey string `yaml:"private_key"`
}

// Provider is an OCI account.
type Provider struct {
	name string
	c    Config
	key  *rsa.PrivateKey
	hc   *http.Client
	now  func() time.Time
}

var _ cloud.Provider = (*Provider)(nil)

// New returns the account named name; its API calls go through base, nil
// for http.DefaultClient.
func New(name string, c Config, base *http.Client) (*Provider, error) {
	if c.Tenancy == "" || c.User == "" || c.Fingerprint == "" || c.Region == "" || c.Compartment == "" {
		return nil, errors.New("oci: tenancy, user, fingerprint, region and compartment are required")
	}
	if len(c.Quotas) > 0 {
		return nil, errors.New("oci: the API reports the account's limits; drop quotas")
	}
	key, err := parseKey(c.PrivateKey)
	if err != nil {
		return nil, fmt.Errorf("oci: %w", err)
	}
	if base == nil {
		base = http.DefaultClient
	}
	return &Provider{name: name, c: c, key: key, hc: base, now: time.Now}, nil
}

func (p *Provider) Name() string             { return p.name }
func (p *Provider) Vendor() cloud.Vendor     { return cloud.OCI }
func (p *Provider) Features() cloud.Features { return cloud.Features{} }

var errNodes = fmt.Errorf("oci: nodes: %w", errors.ErrUnsupported)

func (p *Provider) Create(context.Context, cloud.NodeSpec) (*cloud.Node, error) { return nil, errNodes }
func (p *Provider) Get(context.Context, string) (*cloud.Node, error)            { return nil, errNodes }
func (p *Provider) List(context.Context) ([]*cloud.Node, error)                 { return nil, errNodes }
func (p *Provider) SetLabels(context.Context, string, map[string]string) (*cloud.Node, error) {
	return nil, errNodes
}
func (p *Provider) Delete(context.Context, string) error { return errNodes }

func (p *Provider) Usage(context.Context) (*cloud.Usage, error) {
	return nil, fmt.Errorf("oci: usage: %w", errors.ErrUnsupported)
}

const (
	// burstMbps is a burstable node's bandwidth per OCPU at a 1/8 baseline
	// (Oracle's burstable instances page: "0.5 Gbps for each 12.5% baseline
	// OCPU"); Oracle publishes none for other baselines.
	burstMbps = 500
	// bootGB is a node's boot volume, Oracle's default for Linux images
	// (46.6 GB), billed at the balanced performance of 10 VPUs a GB.
	bootGB   = 47
	bootVPUs = 10
)

func (p *Provider) iaas(region string) string {
	return "https://iaas." + region + ".oraclecloud.com"
}

func (p *Provider) identity(region string) string {
	return "https://identity." + region + ".oci.oraclecloud.com"
}

func (p *Provider) limits(region string) string {
	return "https://limits." + region + ".oci.oraclecloud.com"
}

// priceList is Oracle's public price list.
const priceList = "https://apexapps.oracle.com/pls/apex/cetools/api/v1/products/"

type subscription struct {
	RegionName   string `json:"regionName"`
	IsHomeRegion bool   `json:"isHomeRegion"`
	Status       string `json:"status"`
}

// regions are the subscribed regions, sorted, and the home one.
func (p *Provider) regions(ctx context.Context) ([]string, string, error) {
	var subs []subscription
	if _, err := p.get(ctx, p.identity(p.c.Region)+"/20160918/tenancies/"+p.c.Tenancy+"/regionSubscriptions", true, &subs); err != nil {
		return nil, "", err
	}
	var names []string
	home := ""
	for _, s := range subs {
		if s.Status != "READY" {
			continue
		}
		if _, ok := sites[s.RegionName]; !ok {
			return nil, "", fmt.Errorf("oci: region %s has no site", s.RegionName)
		}
		names = append(names, s.RegionName)
		if s.IsHomeRegion {
			home = s.RegionName
		}
	}
	slices.Sort(names)
	return names, home, nil
}

type shape struct {
	Shape              string   `json:"shape"`
	AvailabilityDomain string   `json:"availabilityDomain"`
	IsFlexible         bool     `json:"isFlexible"`
	BillingType        string   `json:"billingType"`
	Baselines          []string `json:"baselineOcpuUtilizations"`
	QuotaNames         []string `json:"quotaNames"`
	Memory             struct {
		MinInGBs        float64 `json:"minInGBs"`
		MinPerOcpuInGBs float64 `json:"minPerOcpuInGBs"`
	} `json:"memoryOptions"`
	Bandwidth struct {
		DefaultPerOcpuInGbps float64 `json:"defaultPerOcpuInGbps"`
		MinInGbps            float64 `json:"minInGbps"`
		MaxInGbps            float64 `json:"maxInGbps"`
	} `json:"networkingBandwidthOptions"`
	OCPUs struct {
		Min float64 `json:"min"`
		Max float64 `json:"max"`
	} `json:"ocpuOptions"`
}

// flex is a flex shape of the families a region lists, and the ADs that
// list it.
type flex struct {
	shape
	family family
	ads    []string
}

// flexes are the region's flex shapes of the families, by name.
func (p *Provider) flexes(ctx context.Context, region string) ([]*flex, error) {
	all, err := list[shape](ctx, p, p.iaas(region)+"/20160918/shapes", "compartmentId", p.c.Compartment)
	if err != nil {
		return nil, err
	}
	by := map[string]*flex{}
	for _, s := range all {
		fam, ok := families[s.Shape]
		if !ok || !s.IsFlexible {
			continue
		}
		f := by[s.Shape]
		if f == nil {
			f = &flex{shape: s, family: fam}
			by[s.Shape] = f
		}
		if !slices.Contains(f.ads, s.AvailabilityDomain) {
			f.ads = append(f.ads, s.AvailabilityDomain)
		}
	}
	var fs []*flex
	for _, f := range by {
		slices.Sort(f.ads)
		fs = append(fs, f)
	}
	slices.SortFunc(fs, func(a, b *flex) int { return strings.Compare(a.Shape, b.Shape) })
	return fs, nil
}

// size is a node of a flex shape.
type size struct {
	ocpus, gb float64
	// baseline is the share of its OCPUs a burstable node is billed for; 1
	// for a node that isn't.
	baseline float64
	free     bool
}

func (z size) id(shape string) string {
	id := fmt.Sprintf("%s-%gc%gg", shape, z.ocpus, z.gb)
	if z.baseline < 1 {
		id += "-b8"
	}
	if z.free {
		id += "-free"
	}
	return id
}

// sizes are the nodes a relay runs on: 1 and 2 OCPUs at the least memory,
// a burstable OCPU at a 1/8 baseline, and at home the free ones.
func (f *flex) sizes(home bool) []size {
	gb := func(ocpus float64) float64 {
		return max(f.Memory.MinInGBs, ocpus*max(1, f.Memory.MinPerOcpuInGBs))
	}
	var zs []size
	for _, n := range []float64{1, 2} {
		if n >= f.OCPUs.Min && n <= f.OCPUs.Max {
			zs = append(zs, size{ocpus: n, gb: gb(n), baseline: 1})
		}
	}
	if slices.Contains(f.Baselines, "BASELINE_1_8") && f.OCPUs.Min <= 1 {
		zs = append(zs, size{ocpus: 1, gb: gb(1), baseline: 0.125})
	}
	if home && f.BillingType == "LIMITED_FREE" && f.family.freeOCPUHours > 0 {
		for _, n := range []float64{1, 2} {
			if n <= f.freeOCPUs() {
				zs = append(zs, size{ocpus: n, gb: gb(n), baseline: 1, free: true})
			}
		}
	}
	return zs
}

// freeOCPUs are the OCPUs the free hours run all month.
func (f *flex) freeOCPUs() float64 {
	return math.Floor(f.family.freeOCPUHours / cloud.Month.Hours())
}

func (f *flex) plan(z size) cloud.Plan {
	nic := z.ocpus * f.Bandwidth.DefaultPerOcpuInGbps * 1000
	nic = min(max(nic, f.Bandwidth.MinInGbps*1000), f.Bandwidth.MaxInGbps*1000)
	if z.baseline < 1 {
		nic = z.ocpus * burstMbps
	}
	return cloud.Plan{
		ID: z.id(f.Shape), Kind: cloud.KindCloud, CPUs: int(z.ocpus) * f.family.vcpus, DedicatedCPU: z.baseline == 1,
		Arch: f.family.arch, MemoryMiB: int(z.gb * 1024), DiskGB: bootGB, NICMbps: int(nic),
	}
}

type tier struct {
	Model    string   `json:"model"`
	Value    float64  `json:"value"`
	RangeMin *float64 `json:"rangeMin"`
	RangeMax *float64 `json:"rangeMax"`
}

type product struct {
	PartNumber    string `json:"partNumber"`
	Localizations []struct {
		CurrencyCode string `json:"currencyCode"`
		Prices       []tier `json:"prices"`
	} `json:"currencyCodeLocalizations"`
}

// price is a part's pay-as-you-go price past its free tier and the top of
// that tier.
type price struct {
	rate, free float64
}

// prices reads the parts' prices in USD.
func (p *Provider) prices(ctx context.Context, parts []string) (map[string]price, error) {
	out := map[string]price{}
	for _, part := range slices.Sorted(slices.Values(parts)) {
		if _, ok := out[part]; ok {
			continue
		}
		var res struct {
			Items []product `json:"items"`
		}
		if _, err := p.get(ctx, priceList+"?"+query("currencyCode", "USD", "partNumber", part), false, &res); err != nil {
			return nil, err
		}
		pr, ok := usdPrice(res.Items, part)
		if !ok {
			return nil, fmt.Errorf("oci: no USD price for part %s", part)
		}
		out[part] = pr
	}
	return out, nil
}

func usdPrice(items []product, part string) (price, bool) {
	for _, it := range items {
		if it.PartNumber != part {
			continue
		}
		for _, l := range it.Localizations {
			if l.CurrencyCode != "USD" {
				continue
			}
			var pr price
			top := math.Inf(-1)
			found := false
			for _, t := range l.Prices {
				if t.Model != "PAY_AS_YOU_GO" {
					continue
				}
				lo := 0.0
				if t.RangeMin != nil {
					lo = *t.RangeMin
				}
				if t.Value == 0 && lo == 0 && t.RangeMax != nil {
					pr.free = *t.RangeMax
				}
				if lo > top {
					top, pr.rate, found = lo, t.Value, true
				}
			}
			return pr, found
		}
	}
	return price{}, false
}

func usd(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }

// market is what Catalog and Availability read.
type market struct {
	regions []string
	home    string
	flexes  map[string][]*flex
}

func (p *Provider) market(ctx context.Context) (*market, error) {
	regions, home, err := p.regions(ctx)
	if err != nil {
		return nil, err
	}
	m := &market{regions: regions, home: home, flexes: map[string][]*flex{}}
	for _, r := range regions {
		if m.flexes[r], err = p.flexes(ctx, r); err != nil {
			return nil, err
		}
	}
	return m, nil
}

func (p *Provider) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	m, err := p.market(ctx)
	if err != nil {
		return nil, err
	}
	parts := []string{bootStorageSKU, bootVPUSKU}
	for _, r := range m.regions {
		parts = append(parts, sites[r].egressSKU)
		for _, f := range m.flexes[r] {
			parts = append(parts, f.family.ocpuSKU, f.family.memorySKU)
		}
	}
	pr, err := p.prices(ctx, parts)
	if err != nil {
		return nil, err
	}
	boot := bootGB * (pr[bootStorageSKU].rate + bootVPUs*pr[bootVPUSKU].rate) / cloud.Month.Hours()
	c := &cloud.Catalog{AsOf: p.now()}
	plans := map[string]bool{}
	for _, r := range m.regions {
		s := sites[r]
		c.Locations = append(c.Locations, cloud.Location{ID: r, Country: s.country, City: s.city, Lat: s.lat, Lng: s.lng, Zone: r})
		eg := pr[s.egressSKU]
		traffic := cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, PoolIncluded: uint64(eg.free * 1e9), OveragePerGB: usd(eg.rate)}
		for _, f := range m.flexes[r] {
			for _, z := range f.sizes(r == m.home) {
				pl := f.plan(z)
				if !plans[pl.ID] {
					plans[pl.ID] = true
					c.Plans = append(c.Plans, pl)
				}
				term := cloud.Term{Name: "hourly", Increment: time.Second, Commitment: time.Minute,
					Rate: usd((z.ocpus*z.baseline*pr[f.family.ocpuSKU].rate + z.gb*pr[f.family.memorySKU].rate + boot) / 3600)}
				if z.free {
					// The free hours and the free 200 GB of block volumes
					// cover the node and its boot volume.
					term.Name, term.Rate = "always-free", usd(0)
				}
				c.Offers = append(c.Offers, cloud.Offer{Plan: pl.ID, Location: r, Terms: []cloud.Term{term}, Traffic: traffic})
			}
		}
	}
	return c, nil
}

type limitValue struct {
	AvailabilityDomain string `json:"availabilityDomain"`
	Value              int64  `json:"value"`
}

type availability struct {
	Used int64 `json:"used"`
}

// cores is the OCPU limit of a flex shape in a region, over the ADs that
// list it and within its regional limit, and the OCPUs used; -1 if the
// shape names no core limit.
func (p *Provider) cores(ctx context.Context, region string, f *flex) (limit, used int64, err error) {
	base := p.limits(region) + "/20190729"
	read := func(name string, ad string) (int64, error) {
		var a availability
		q := []string{"compartmentId", p.c.Tenancy}
		if ad != "" {
			q = append(q, "availabilityDomain", ad)
		}
		_, err := p.get(ctx, base+"/services/compute/limits/"+name+"/resourceAvailability?"+query(q...), true, &a)
		return a.Used, err
	}
	limit = -1
	for _, name := range f.QuotaNames {
		if !strings.Contains(name, "-core-") {
			continue
		}
		vs, err := list[limitValue](ctx, p, base+"/limitValues", "compartmentId", p.c.Tenancy, "name", name, "serviceName", "compute")
		if err != nil {
			return 0, 0, err
		}
		if strings.Contains(name, "-regional-") {
			for _, v := range vs {
				if limit < 0 || v.Value < limit {
					limit = v.Value
				}
				if v.Value > 0 {
					u, err := read(name, "")
					if err != nil {
						return 0, 0, err
					}
					used = max(used, u)
				}
			}
			continue
		}
		var sum, usedAD int64
		for _, v := range vs {
			if !slices.Contains(f.ads, v.AvailabilityDomain) {
				continue
			}
			sum += v.Value
			if v.Value > 0 {
				u, err := read(name, v.AvailabilityDomain)
				if err != nil {
					return 0, 0, err
				}
				usedAD += u
			}
		}
		if limit < 0 || sum < limit {
			limit = sum
		}
		used = max(used, usedAD)
	}
	return limit, used, nil
}

func (p *Provider) Availability(ctx context.Context) (*cloud.Availability, error) {
	m, err := p.market(ctx)
	if err != nil {
		return nil, err
	}
	a := &cloud.Availability{AsOf: p.now()}
	for _, r := range m.regions {
		for _, f := range m.flexes[r] {
			var ids, free []string
			for _, z := range f.sizes(r == m.home) {
				a.Orderable = append(a.Orderable, cloud.PlanAt{Plan: z.id(f.Shape), Location: r})
				ids = append(ids, z.id(f.Shape))
				if z.free {
					free = append(free, z.id(f.Shape))
				}
			}
			limit, used, err := p.cores(ctx, r, f)
			if err != nil {
				return nil, err
			}
			vcpus := int64(f.family.vcpus)
			if limit >= 0 {
				a.Quotas = append(a.Quotas, cloud.Quota{Location: r, Resource: cloud.ResourceCPUs, Plans: ids, Limit: limit * vcpus, Used: used * vcpus})
			}
			if len(free) > 0 {
				// Every OCPU of the shape spends the free hours.
				a.Quotas = append(a.Quotas, cloud.Quota{Location: r, Resource: cloud.ResourceCPUs, Plans: free,
					Limit: int64(f.freeOCPUs()) * vcpus, Used: used * vcpus})
			}
		}
	}
	return a, nil
}
