// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package ovh is the cloud driver for OVHcloud Public Cloud.
package ovh

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net/http"
	"net/netip"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"golang.org/x/oauth2"
	"golang.org/x/oauth2/clientcredentials"
	"golang.org/x/sync/errgroup"
	"gopkg.in/yaml.v3"
)

func init() {
	cloud.Register("ovh", func(name string, entry *yaml.Node) (cloud.Provider, error) {
		var c Config
		if err := cloud.DecodeEntry(entry, &c); err != nil {
			return nil, err
		}
		return New(name, c, nil)
	})
}

// Config is an ovh provider's config entry.
type Config struct {
	cloud.Common `yaml:",inline"`
	Endpoint     string `yaml:"endpoint"`
	ClientID     string `yaml:"client_id"`
	ClientSecret string `yaml:"client_secret"`
	// ProjectID is empty to use the account's only Public Cloud project.
	ProjectID string `yaml:"project_id"`
	// Subsidiary is the account's OVH subsidiary, whose catalog prices it;
	// empty is the endpoint's default.
	Subsidiary string `yaml:"subsidiary"`
}

type endpoint struct {
	api, token, subsidiary string
}

// endpoints are the API endpoints; ovh-ca also serves the USD-billed world
// subsidiary (WE), and CAD-billed accounts there set subsidiary CA.
var endpoints = map[string]endpoint{
	"ovh-us": {"https://api.us.ovhcloud.com/1.0", "https://auth.us.ovhcloud.com/oauth2/token", "US"},
	"ovh-ca": {"https://api.ca.ovhcloud.com/1.0", "https://auth.ca.ovhcloud.com/oauth2/token", "WE"},
	"ovh-eu": {"https://api.eu.ovhcloud.com/1.0", "https://auth.eu.ovhcloud.com/oauth2/token", "FR"},
}

const (
	hourly  = "hourly"
	monthly = "monthly"
	// managedPrefix marks the instances this package created: v1 instances
	// have no labels.
	managedPrefix = "managed-"
	// zone is the vRack's scope, which spans every region.
	zone = "vrack"
	gib  = 1 << 30
	// catalogUnit is the catalog's price unit.
	catalogUnit = 1e-8
	// pricesTTL is how long parsed catalog prices serve Usage.
	pricesTTL = 6 * time.Hour
)

// Provider is an OVHcloud Public Cloud project.
type Provider struct {
	name     string
	quotas   map[cloud.Resource]int64
	endpoint endpoint
	project  string
	public   *http.Client
	authed   *http.Client
	now      func() time.Time

	mu        sync.Mutex
	prices    *prices
	pricesAt  time.Time
	flavorIDs map[string]string
}

var _ cloud.Provider = (*Provider)(nil)

// New returns the project c opens. API calls and token requests go through
// base; nil is http.DefaultClient.
func New(name string, c Config, base *http.Client) (*Provider, error) {
	ep, ok := endpoints[c.Endpoint]
	if !ok {
		return nil, fmt.Errorf("unknown endpoint %q", c.Endpoint)
	}
	if c.ClientID == "" || c.ClientSecret == "" {
		return nil, errors.New("client_id and client_secret are required")
	}
	if c.Subsidiary != "" {
		ep.subsidiary = c.Subsidiary
	}
	if base == nil {
		base = http.DefaultClient
	}
	cc := clientcredentials.Config{
		ClientID:     c.ClientID,
		ClientSecret: c.ClientSecret,
		TokenURL:     ep.token,
		Scopes:       []string{"all"},
	}
	ts := cc.TokenSource(context.WithValue(context.Background(), oauth2.HTTPClient, base))
	return &Provider{
		name:      name,
		quotas:    c.Quotas,
		endpoint:  ep,
		project:   c.ProjectID,
		public:    base,
		authed:    &http.Client{Transport: &oauth2.Transport{Source: ts, Base: base.Transport}, Timeout: base.Timeout},
		now:       time.Now,
		flavorIDs: map[string]string{},
	}, nil
}

func (p *Provider) Name() string             { return p.name }
func (p *Provider) Vendor() cloud.Vendor     { return cloud.OVH }
func (p *Provider) Features() cloud.Features { return cloud.Features{PrivateNetwork: true} }

// apiError is an error response from the API.
type apiError struct {
	Status     int
	Class      string `json:"class"`
	Message    string `json:"message"`
	RetryAfter time.Duration
}

func (e *apiError) Error() string {
	return fmt.Sprintf("ovh: %d %s: %s", e.Status, e.Class, e.Message)
}

func (p *Provider) call(ctx context.Context, method, path string, in, out any) error {
	return p.do(ctx, p.authed, method, path, in, out)
}

func (p *Provider) do(ctx context.Context, c *http.Client, method, path string, in, out any) error {
	var body io.Reader
	if in != nil {
		b, err := json.Marshal(in)
		if err != nil {
			return err
		}
		body = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, p.endpoint.api+path, body)
	if err != nil {
		return err
	}
	req.Header.Set("Accept", "application/json")
	if in != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := c.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	b, err := io.ReadAll(res.Body)
	if err != nil {
		return err
	}
	if res.StatusCode < 200 || res.StatusCode > 299 {
		e := &apiError{Status: res.StatusCode}
		json.Unmarshal(b, e)
		if s, err := strconv.Atoi(res.Header.Get("Retry-After")); err == nil {
			e.RetryAfter = time.Duration(s) * time.Second
		}
		return wrap(e)
	}
	if out == nil || len(bytes.TrimSpace(b)) == 0 {
		return nil
	}
	return json.Unmarshal(b, out)
}

func wrap(err error) error {
	var e *apiError
	if !errors.As(err, &e) {
		return err
	}
	msg := strings.ToLower(e.Message)
	switch {
	case e.Status == http.StatusNotFound:
		return fmt.Errorf("%w: %w", cloud.ErrNotFound, err)
	case e.Status == http.StatusTooManyRequests:
		return &cloud.RateLimitError{RetryAfter: max(e.RetryAfter, time.Second), Err: err}
	case strings.Contains(msg, "quota"):
		return fmt.Errorf("%w: %w", cloud.ErrQuota, err)
	case strings.Contains(msg, "not available") || strings.Contains(msg, "no valid host"):
		return fmt.Errorf("%w: %w", cloud.ErrSoldOut, err)
	case e.Status == http.StatusConflict:
		return fmt.Errorf("%w: %w", cloud.ErrExists, err)
	}
	return err
}

// projectPath is the project's API path, discovering the project if it
// isn't configured.
func (p *Provider) projectPath(ctx context.Context) (string, error) {
	p.mu.Lock()
	project := p.project
	p.mu.Unlock()
	if project == "" {
		var ids []string
		if err := p.call(ctx, "GET", "/cloud/project", nil, &ids); err != nil {
			return "", err
		}
		if len(ids) != 1 {
			return "", fmt.Errorf("account has %d Public Cloud projects; set project_id", len(ids))
		}
		project = ids[0]
		p.mu.Lock()
		p.project = project
		p.mu.Unlock()
	}
	return "/cloud/project/" + url.PathEscape(project), nil
}

type region struct {
	Name               string    `json:"name"`
	DatacenterLocation string    `json:"datacenterLocation"`
	CountryCode        string    `json:"countryCode"`
	Services           []service `json:"services"`
}

type service struct {
	Name   string `json:"name"`
	Status string `json:"status"`
}

func (r region) instances() bool {
	return slices.Contains(r.Services, service{Name: "instance", Status: "UP"})
}

type site struct {
	city     string
	lat, lng float64
}

// sites are datacenter locations' coordinates; the API has none.
var sites = map[string]site{
	"US-EAST-VA": {"Vint Hill", 38.75, -77.67},
	"US-WEST-OR": {"Hillsboro", 45.54, -122.95},
	"BHS":        {"Beauharnois", 45.31, -73.87},
	"TOR":        {"Toronto", 43.65, -79.38},
	"GRA":        {"Gravelines", 50.99, 2.13},
	"RBX":        {"Roubaix", 50.69, 3.17},
	"SBG":        {"Strasbourg", 48.57, 7.75},
	"PAR":        {"Paris", 48.86, 2.35},
	"DE":         {"Frankfurt", 50.11, 8.68},
	"LIM":        {"Limburg", 50.38, 8.06},
	"UK":         {"London", 51.51, -0.13},
	"ERI":        {"Erith", 51.48, 0.18},
	"WAW":        {"Warsaw", 52.23, 21.01},
	"MIL":        {"Milan", 45.46, 9.19},
	"SGP":        {"Singapore", 1.35, 103.82},
	"SYD":        {"Sydney", -33.87, 151.21},
	"MUM":        {"Mumbai", 19.08, 72.88},
}

// regions are the project's regions that run instances at known sites.
func (p *Provider) regions(ctx context.Context, project string) ([]region, error) {
	var names []string
	if err := p.call(ctx, "GET", project+"/region", nil, &names); err != nil {
		return nil, err
	}
	rs := make([]region, len(names))
	g, gctx := errgroup.WithContext(ctx)
	g.SetLimit(8)
	for i, name := range names {
		g.Go(func() error {
			return p.call(gctx, "GET", project+"/region/"+url.PathEscape(name), nil, &rs[i])
		})
	}
	if err := g.Wait(); err != nil {
		return nil, err
	}
	return slices.DeleteFunc(rs, func(r region) bool {
		_, ok := sites[r.DatacenterLocation]
		return !r.instances() || !ok
	}), nil
}

func location(r region) cloud.Location {
	s := sites[r.DatacenterLocation]
	country := strings.ToUpper(r.CountryCode)
	if country == "UK" {
		country = "GB"
	}
	return cloud.Location{ID: r.Name, Country: country, City: s.city, Lat: s.lat, Lng: s.lng, Zone: zone}
}

type flavor struct {
	ID                string `json:"id"`
	Name              string `json:"name"`
	Region            string `json:"region"`
	OSType            string `json:"osType"`
	Vcpus             int    `json:"vcpus"`
	RAM               int    `json:"ram"`
	Disk              int    `json:"disk"`
	OutboundBandwidth int    `json:"outboundBandwidth"`
	Available         bool   `json:"available"`
	PlanCodes         struct {
		Monthly *string `json:"monthly"`
		Hourly  *string `json:"hourly"`
	} `json:"planCodes"`
}

func (p *Provider) flavors(ctx context.Context, project, region string) ([]flavor, error) {
	path := project + "/flavor"
	if region != "" {
		path += "?region=" + url.QueryEscape(region)
	}
	var fs []flavor
	if err := p.call(ctx, "GET", path, nil, &fs); err != nil {
		return nil, err
	}
	fs = slices.DeleteFunc(fs, func(f flavor) bool { return f.OSType != "linux" })
	p.mu.Lock()
	for _, f := range fs {
		p.flavorIDs[f.ID] = f.Name
	}
	p.mu.Unlock()
	return fs, nil
}

func plan(f flavor) cloud.Plan {
	return cloud.Plan{
		ID:        f.Name,
		Kind:      cloud.KindCloud,
		CPUs:      f.Vcpus,
		Arch:      "amd64",
		MemoryMiB: f.RAM * 1024,
		DiskGB:    f.Disk,
		NICMbps:   f.OutboundBandwidth,
	}
}

type pricing struct {
	Price      int64    `json:"price"`
	Quantity   quantity `json:"quantity"`
	Capacities []string `json:"capacities"`
}

type quantity struct {
	Min int64  `json:"min"`
	Max *int64 `json:"max"`
}

type catalog struct {
	Locale struct {
		CurrencyCode string `json:"currencyCode"`
	} `json:"locale"`
	Addons []struct {
		PlanCode string    `json:"planCode"`
		Pricings []pricing `json:"pricings"`
	} `json:"addons"`
}

// prices are the catalog's prices by plan code.
type prices struct {
	currency string
	byCode   map[string][]pricing
}

func (p *Provider) loadPrices(ctx context.Context) (*prices, error) {
	p.mu.Lock()
	if p.prices != nil && p.now().Sub(p.pricesAt) < pricesTTL {
		defer p.mu.Unlock()
		return p.prices, nil
	}
	p.mu.Unlock()
	var c catalog
	if err := p.do(ctx, p.public, "GET", "/order/catalog/public/cloud?ovhSubsidiary="+p.endpoint.subsidiary, nil, &c); err != nil {
		return nil, err
	}
	pr := &prices{currency: c.Locale.CurrencyCode, byCode: map[string][]pricing{}}
	for _, a := range c.Addons {
		pr.byCode[a.PlanCode] = a.Pricings
	}
	p.mu.Lock()
	p.prices, p.pricesAt = pr, p.now()
	p.mu.Unlock()
	return pr, nil
}

func (pr *prices) money(amount int64) cloud.Money {
	return cloud.Money{Amount: float64(amount) * catalogUnit, Currency: pr.currency}
}

// recurring is a plan code's price per increment, excluding installation
// and upgrade fees.
func (pr *prices) recurring(code string) (cloud.Money, bool) {
	for _, x := range pr.byCode[code] {
		if len(x.Capacities) == 0 || slices.Contains(x.Capacities, "consumption") || slices.Contains(x.Capacities, "renew") {
			return pr.money(x.Price), true
		}
	}
	return cloud.Money{}, false
}

// egress is a region's billing of outbound instance traffic: the free
// bytes per project and the price per GB beyond them, if metered.
func (pr *prices) egress(region string) (free uint64, perGB cloud.Money, metered bool) {
	for _, x := range pr.byCode["bandwidth_instance_out.consumption."+region] {
		if x.Price == 0 && x.Quantity.Max != nil {
			free = uint64(*x.Quantity.Max) * gib
		}
		if x.Price > 0 {
			m := pr.money(x.Price)
			m.Amount = m.Amount * 1e9 / gib
			return free, m, true
		}
	}
	return 0, cloud.Money{}, false
}

// ipv4 is the monthly price of a region's public IPv4 address, or nil if free.
func (pr *prices) ipv4(region string) *cloud.Money {
	for _, code := range []string{"publicip.ip.hour.consumption." + region, "publicip.ip.hour.consumption"} {
		if m, ok := pr.recurring(code); ok {
			if m.Amount == 0 {
				return nil
			}
			m.Amount *= float64(cloud.Month / time.Hour)
			return &m
		}
	}
	return nil
}

func (pr *prices) offer(f flavor) (cloud.Offer, bool) {
	if f.PlanCodes.Hourly == nil {
		return cloud.Offer{}, false
	}
	rate, ok := pr.recurring(*f.PlanCodes.Hourly)
	if !ok {
		return cloud.Offer{}, false
	}
	o := cloud.Offer{
		Plan:     f.Name,
		Location: f.Region,
		Terms:    []cloud.Term{{Name: hourly, Rate: rate, Increment: time.Hour, Commitment: time.Hour}},
		IPv4:     pr.ipv4(f.Region),
	}
	if f.PlanCodes.Monthly != nil {
		if rate, ok := pr.recurring(*f.PlanCodes.Monthly); ok {
			o.Terms = append(o.Terms, cloud.Term{Name: monthly, Rate: rate, Increment: cloud.Month, Commitment: cloud.Month})
		}
	}
	if _, perGB, metered := pr.egress(f.Region); metered {
		o.Traffic = cloud.Traffic{Metered: true, Pool: cloud.PoolLocation, OveragePerGB: perGB}
	}
	return o, true
}

func (p *Provider) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c := &cloud.Catalog{AsOf: p.now()}
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	rs, err := p.regions(ctx, project)
	if err != nil {
		return nil, err
	}
	fs, err := p.flavors(ctx, project, "")
	if err != nil {
		return nil, err
	}
	pr, err := p.loadPrices(ctx)
	if err != nil {
		return nil, err
	}
	known := map[string]bool{}
	for _, r := range rs {
		c.Locations = append(c.Locations, location(r))
		known[r.Name] = true
	}
	plans := map[string]bool{}
	offers := map[cloud.PlanAt]bool{}
	for _, f := range fs {
		if !known[f.Region] {
			continue
		}
		o, ok := pr.offer(f)
		at := cloud.PlanAt{Plan: f.Name, Location: f.Region}
		if !ok || offers[at] {
			continue
		}
		offers[at] = true
		c.Offers = append(c.Offers, o)
		if !plans[f.Name] {
			plans[f.Name] = true
			c.Plans = append(c.Plans, plan(f))
		}
	}
	return c, nil
}

type quota struct {
	Region   string `json:"region"`
	Instance *struct {
		MaxCores      int64 `json:"maxCores"`
		MaxInstances  int64 `json:"maxInstances"`
		MaxRAM        int64 `json:"maxRam"`
		UsedCores     int64 `json:"usedCores"`
		UsedInstances int64 `json:"usedInstances"`
		UsedRAM       int64 `json:"usedRAM"`
	} `json:"instance"`
}

func (p *Provider) Availability(ctx context.Context) (*cloud.Availability, error) {
	a := &cloud.Availability{AsOf: p.now()}
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	rs, err := p.regions(ctx, project)
	if err != nil {
		return nil, err
	}
	fs, err := p.flavors(ctx, project, "")
	if err != nil {
		return nil, err
	}
	pr, err := p.loadPrices(ctx)
	if err != nil {
		return nil, err
	}
	known := map[string]bool{}
	for _, r := range rs {
		known[r.Name] = true
	}
	seen := map[cloud.PlanAt]bool{}
	plans := map[string]cloud.Plan{}
	for _, f := range fs {
		at := cloud.PlanAt{Plan: f.Name, Location: f.Region}
		if _, priced := pr.offer(f); !known[f.Region] || !priced || seen[at] {
			continue
		}
		seen[at] = true
		plans[f.Name] = plan(f)
		if f.Available {
			a.Orderable = append(a.Orderable, at)
		}
	}
	var qs []quota
	if err := p.call(ctx, "GET", project+"/quota", nil, &qs); err != nil {
		return nil, err
	}
	for _, q := range qs {
		if q.Instance == nil || !known[q.Region] {
			continue
		}
		i := q.Instance
		a.Quotas = append(a.Quotas,
			cloud.Quota{Location: q.Region, Resource: cloud.ResourceInstances, Limit: i.MaxInstances, Used: i.UsedInstances},
			cloud.Quota{Location: q.Region, Resource: cloud.ResourceCPUs, Limit: i.MaxCores, Used: i.UsedCores},
			cloud.Quota{Location: q.Region, Resource: cloud.ResourceMemoryMiB, Limit: i.MaxRAM, Used: i.UsedRAM},
		)
	}
	if len(p.quotas) > 0 {
		nodes, err := p.List(ctx)
		if err != nil {
			return nil, err
		}
		a.Quotas = append(a.Quotas, cloud.ConfigQuotas(p.quotas, nodes, slices.Collect(maps.Values(plans)))...)
	}
	return a, nil
}

type usage struct {
	Period struct {
		From time.Time `json:"from"`
		To   time.Time `json:"to"`
	} `json:"period"`
	HourlyUsage struct {
		InstanceBandwidth []struct {
			Region            string `json:"region"`
			OutgoingBandwidth struct {
				Quantity struct {
					Unit  string  `json:"unit"`
					Value float64 `json:"value"`
				} `json:"quantity"`
			} `json:"outgoingBandwidth"`
		} `json:"instanceBandwidth"`
	} `json:"hourlyUsage"`
	TotalPrice struct {
		CurrencyCode string  `json:"currencyCode"`
		Value        float64 `json:"value"`
	} `json:"totalPrice"`
}

func (p *Provider) Usage(ctx context.Context) (*cloud.Usage, error) {
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	var cur usage
	if err := p.call(ctx, "GET", project+"/usage/current", nil, &cur); err != nil {
		return nil, err
	}
	pr, err := p.loadPrices(ctx)
	if err != nil {
		return nil, err
	}
	u := &cloud.Usage{
		AsOf:        p.now(),
		PeriodStart: cur.Period.From,
		PeriodEnd:   cur.Period.To,
		Accrued:     &cloud.Money{Amount: cur.TotalPrice.Value, Currency: cur.TotalPrice.CurrencyCode},
	}
	for _, b := range cur.HourlyUsage.InstanceBandwidth {
		free, perGB, metered := pr.egress(b.Region)
		if !metered {
			continue
		}
		q := b.OutgoingBandwidth.Quantity
		used := q.Value
		if q.Unit == "GiB" {
			used *= gib
		}
		u.Pools = append(u.Pools, cloud.TrafficPool{
			Scope:        cloud.PoolLocation,
			Location:     b.Region,
			Included:     free,
			Used:         uint64(used),
			OveragePerGB: perGB,
		})
	}
	is, err := p.instances(ctx, project)
	if err != nil {
		return nil, err
	}
	for _, i := range is {
		nu := cloud.NodeUsage{Node: i.ID}
		if i.CurrentMonthOutgoingTraffic != nil {
			nu.EgressBytes = *i.CurrentMonthOutgoingTraffic
		}
		u.Nodes = append(u.Nodes, nu)
	}
	return u, nil
}

type instance struct {
	ID          string    `json:"id"`
	Name        string    `json:"name"`
	Status      string    `json:"status"`
	Region      string    `json:"region"`
	FlavorID    string    `json:"flavorId"`
	Flavor      *flavor   `json:"flavor"`
	PlanCode    string    `json:"planCode"`
	Created     time.Time `json:"created"`
	IPAddresses []struct {
		IP      string `json:"ip"`
		Type    string `json:"type"`
		Version int    `json:"version"`
	} `json:"ipAddresses"`
	MonthlyBilling *struct {
		Since  time.Time `json:"since"`
		Status string    `json:"status"`
	} `json:"monthlyBilling"`
	CurrentMonthOutgoingTraffic *uint64 `json:"currentMonthOutgoingTraffic"`
}

func (p *Provider) instances(ctx context.Context, project string) ([]instance, error) {
	var is []instance
	if err := p.call(ctx, "GET", project+"/instance", nil, &is); err != nil {
		return nil, err
	}
	return is, nil
}

// flavorName names a flavor ID, asking the API about IDs not yet seen.
func (p *Provider) flavorName(ctx context.Context, project, id string) (string, error) {
	p.mu.Lock()
	name, ok := p.flavorIDs[id]
	p.mu.Unlock()
	if ok || id == "" {
		return name, nil
	}
	var f flavor
	if err := p.call(ctx, "GET", project+"/flavor/"+url.PathEscape(id), nil, &f); err != nil {
		return "", err
	}
	p.mu.Lock()
	p.flavorIDs[id] = f.Name
	p.mu.Unlock()
	return f.Name, nil
}

func (p *Provider) node(ctx context.Context, project string, i instance) (*cloud.Node, error) {
	var plan string
	if i.Flavor != nil && i.Flavor.Name != "" {
		plan = i.Flavor.Name
	} else {
		var err error
		if plan, err = p.flavorName(ctx, project, i.FlavorID); err != nil {
			return nil, err
		}
	}
	n := &cloud.Node{
		Provider:  p.name,
		ID:        i.ID,
		Name:      i.Name,
		Location:  i.Region,
		Plan:      plan,
		State:     state(i.Status),
		Labels:    map[string]string{},
		CreatedAt: i.Created,
		Term:      hourly,
	}
	if name, ok := strings.CutPrefix(i.Name, managedPrefix); ok {
		n.Name, n.Managed = name, true
	}
	if i.MonthlyBilling != nil {
		n.Term = monthly
	}
	for _, a := range i.IPAddresses {
		ip, err := netip.ParseAddr(a.IP)
		if err != nil || a.Type != "public" {
			continue
		}
		if ip.Is4() {
			n.IPv4 = append(n.IPv4, ip)
		} else {
			n.IPv6 = append(n.IPv6, ip)
		}
	}
	n.PaidThrough = paidThrough(i.Created, n.Term, p.now())
	return n, nil
}

// paidThrough is the end of a node's started hour, or of the calendar month
// on the monthly term.
func paidThrough(created time.Time, term string, now time.Time) time.Time {
	if created.IsZero() {
		return time.Time{}
	}
	if now.Before(created) {
		now = created
	}
	if term == monthly {
		utc := now.UTC()
		return time.Date(utc.Year(), utc.Month(), 1, 0, 0, 0, 0, time.UTC).AddDate(0, 1, 0)
	}
	return created.Add(now.Sub(created).Truncate(time.Hour) + time.Hour)
}

func state(s string) cloud.State {
	switch s {
	case "BUILD", "BUILDING", "REBUILD":
		return cloud.StateProvisioning
	case "ACTIVE":
		return cloud.StateRunning
	case "SHUTOFF", "STOPPED", "SUSPENDED", "SHELVED", "SHELVED_OFFLOADED", "PAUSED":
		return cloud.StateStopped
	case "DELETING", "DELETED", "SOFT_DELETED":
		return cloud.StateDeleting
	case "ERROR":
		return cloud.StateFailed
	}
	return cloud.StateUnknown
}

func (p *Provider) List(ctx context.Context) ([]*cloud.Node, error) {
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	is, err := p.instances(ctx, project)
	if err != nil {
		return nil, err
	}
	nodes := make([]*cloud.Node, 0, len(is))
	for _, i := range is {
		n, err := p.node(ctx, project, i)
		if err != nil {
			return nil, err
		}
		nodes = append(nodes, n)
	}
	return nodes, nil
}

func (p *Provider) instance(ctx context.Context, project, id string) (instance, error) {
	var i instance
	err := p.call(ctx, "GET", project+"/instance/"+url.PathEscape(id), nil, &i)
	return i, err
}

func (p *Provider) Get(ctx context.Context, id string) (*cloud.Node, error) {
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	i, err := p.instance(ctx, project, id)
	if err != nil {
		return nil, err
	}
	return p.node(ctx, project, i)
}

func (p *Provider) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	switch {
	case spec.Term != "" && spec.Term != hourly && spec.Term != monthly:
		return nil, fmt.Errorf("term %q: %w", spec.Term, cloud.ErrUnsupported)
	case len(spec.SSHKeys) > 1:
		return nil, fmt.Errorf("%d ssh keys: %w", len(spec.SSHKeys), cloud.ErrUnsupported)
	case spec.NoIPv4:
		return nil, fmt.Errorf("ipv6-only: %w", cloud.ErrUnsupported)
	case spec.Firewall != "":
		return nil, fmt.Errorf("firewall: %w", cloud.ErrUnsupported)
	}
	project, err := p.projectPath(ctx)
	if err != nil {
		return nil, err
	}
	is, err := p.instances(ctx, project)
	if err != nil {
		return nil, err
	}
	name := managedPrefix + spec.Name
	for _, i := range is {
		if i.Name == name || i.Name == spec.Name {
			n, err := p.node(ctx, project, i)
			if err != nil {
				return nil, err
			}
			return n, cloud.ErrExists
		}
	}
	fs, err := p.flavors(ctx, project, spec.Location)
	if err != nil {
		return nil, err
	}
	i := slices.IndexFunc(fs, func(f flavor) bool { return f.Name == spec.Plan && f.Region == spec.Location })
	if i < 0 {
		return nil, fmt.Errorf("flavor %s at %s: %w", spec.Plan, spec.Location, cloud.ErrNotFound)
	}
	f := fs[i]
	if !f.Available {
		return nil, fmt.Errorf("flavor %s at %s: %w", spec.Plan, spec.Location, cloud.ErrSoldOut)
	}
	if spec.Term == monthly && f.PlanCodes.Monthly == nil {
		return nil, fmt.Errorf("monthly term for %s: %w", spec.Plan, cloud.ErrUnsupported)
	}
	image, err := p.image(ctx, project, spec.Location, spec.Image)
	if err != nil {
		return nil, err
	}
	req := struct {
		Name           string `json:"name"`
		Region         string `json:"region"`
		FlavorID       string `json:"flavorId"`
		ImageID        string `json:"imageId"`
		SSHKeyID       string `json:"sshKeyId,omitempty"`
		UserData       string `json:"userData,omitempty"`
		MonthlyBilling bool   `json:"monthlyBilling"`
	}{
		Name:           name,
		Region:         spec.Location,
		FlavorID:       f.ID,
		ImageID:        image,
		UserData:       string(spec.UserData),
		MonthlyBilling: spec.Term == monthly,
	}
	if len(spec.SSHKeys) == 1 {
		if req.SSHKeyID, err = p.sshKey(ctx, project, spec.SSHKeys[0]); err != nil {
			return nil, err
		}
	}
	var created instance
	if err := p.call(ctx, "POST", project+"/instance", req, &created); err != nil {
		return nil, err
	}
	return p.node(ctx, project, created)
}

func (p *Provider) image(ctx context.Context, project, region, image string) (string, error) {
	if image == "" || image == cloud.DefaultImage {
		image = "Ubuntu 24.04"
	}
	var images []struct {
		ID   string `json:"id"`
		Name string `json:"name"`
	}
	path := project + "/image?osType=linux&region=" + url.QueryEscape(region)
	if err := p.call(ctx, "GET", path, nil, &images); err != nil {
		return "", err
	}
	for _, i := range images {
		if i.Name == image {
			return i.ID, nil
		}
	}
	return "", fmt.Errorf("image %s at %s: %w", image, region, cloud.ErrNotFound)
}

// sshKey finds or adds an authorized key, matching on type and key data.
func (p *Provider) sshKey(ctx context.Context, project, authorized string) (string, error) {
	type key struct {
		ID        string `json:"id,omitempty"`
		Name      string `json:"name"`
		PublicKey string `json:"publicKey"`
	}
	var keys []key
	if err := p.call(ctx, "GET", project+"/sshkey", nil, &keys); err != nil {
		return "", err
	}
	id := keyID(authorized)
	for _, k := range keys {
		if keyID(k.PublicKey) == id {
			return k.ID, nil
		}
	}
	sum := sha256.Sum256([]byte(id))
	var k key
	if err := p.call(ctx, "POST", project+"/sshkey", key{Name: "strims-" + hex.EncodeToString(sum[:6]), PublicKey: authorized}, &k); err != nil {
		return "", err
	}
	return k.ID, nil
}

func keyID(authorized string) string {
	f := strings.Fields(authorized)
	if len(f) < 2 {
		return authorized
	}
	return f[0] + " " + f[1]
}

func (p *Provider) SetLabels(context.Context, string, map[string]string) (*cloud.Node, error) {
	return nil, fmt.Errorf("labels: %w", cloud.ErrUnsupported)
}

func (p *Provider) Delete(ctx context.Context, id string) error {
	project, err := p.projectPath(ctx)
	if err != nil {
		return err
	}
	i, err := p.instance(ctx, project, id)
	if err != nil {
		return err
	}
	if !strings.HasPrefix(i.Name, managedPrefix) {
		return fmt.Errorf("instance %s: %w", id, cloud.ErrUnmanaged)
	}
	return p.call(ctx, "DELETE", project+"/instance/"+url.PathEscape(id), nil, nil)
}
