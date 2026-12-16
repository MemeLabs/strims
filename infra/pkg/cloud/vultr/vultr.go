// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package vultr is the cloud driver for Vultr.
package vultr

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"math"
	"net/http"
	"net/netip"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/vultr/govultr/v3"
	"gopkg.in/yaml.v3"
)

func init() {
	cloud.Register("vultr", func(name string, entry *yaml.Node) (cloud.Provider, error) {
		var c struct {
			cloud.Common `yaml:",inline"`
			APIKey       string `yaml:"api_key"`
		}
		if err := cloud.DecodeEntry(entry, &c); err != nil {
			return nil, err
		}
		if c.APIKey == "" {
			return nil, errors.New("api_key is required")
		}
		return New(name, c.APIKey, c.Quotas, nil), nil
	})
}

const (
	hourly   = "hourly"
	baseURL  = "https://api.vultr.com/v2"
	currency = "USD"
	// gib is the size of the GB Vultr's bandwidth allowances and usage count in.
	gib = 1 << 30
	// managedTag marks a managed instance; the other tags are labels as k=v.
	managedTag = cloud.ManagedLabel + "=true"
	// planTTL bounds how long plan prices are kept for PaidThrough.
	planTTL = 6 * time.Hour
)

// images maps cloud image names to Vultr OS names.
var images = map[string]string{
	"ubuntu-24.04": "Ubuntu 24.04 LTS x64",
}

// coords locates Vultr regions; the API names a region's city but not where
// it is.
var coords = map[string][2]float64{
	"ams": {52.37, 4.90},
	"atl": {33.75, -84.39},
	"blr": {12.97, 77.59},
	"bom": {19.08, 72.88},
	"cdg": {48.86, 2.35},
	"del": {28.61, 77.21},
	"dfw": {32.78, -96.80},
	"ewr": {40.55, -74.46},
	"fra": {50.11, 8.68},
	"hnl": {21.31, -157.86},
	"icn": {37.57, 126.98},
	"itm": {34.69, 135.50},
	"jnb": {-26.20, 28.05},
	"lax": {34.05, -118.24},
	"lhr": {51.51, -0.13},
	"mad": {40.42, -3.70},
	"man": {53.48, -2.24},
	"mel": {-37.81, 144.96},
	"mex": {19.43, -99.13},
	"mia": {25.76, -80.19},
	"mxp": {45.46, 9.19},
	"nrt": {35.68, 139.69},
	"ord": {41.88, -87.63},
	"sao": {-23.55, -46.63},
	"scl": {-33.45, -70.67},
	"sea": {47.61, -122.33},
	"sgp": {1.35, 103.82},
	"sjc": {37.34, -121.89},
	"sto": {59.33, 18.07},
	"syd": {-33.87, 151.21},
	"tlv": {32.09, 34.78},
	"waw": {52.23, 21.01},
	"yto": {43.65, -79.38},
}

// Provider is a Vultr account.
type Provider struct {
	name   string
	key    string
	quotas map[cloud.Resource]int64
	client *http.Client
	now    func() time.Time

	mu       sync.Mutex
	prices   map[cloud.PlanAt]price
	pricedAt time.Time
}

var _ cloud.Provider = (*Provider)(nil)

// New returns the account apiKey opens; quotas are its limits and client nil
// is a default client.
func New(name, apiKey string, quotas map[cloud.Resource]int64, client *http.Client) *Provider {
	if client == nil {
		client = &http.Client{Timeout: time.Minute}
	}
	return &Provider{name: name, key: apiKey, quotas: quotas, client: client, now: time.Now}
}

func (p *Provider) Name() string         { return p.name }
func (p *Provider) Vendor() cloud.Vendor { return cloud.Vultr }

func (p *Provider) Features() cloud.Features {
	return cloud.Features{Labels: true, Firewall: true, PrivateNetwork: true, IPv6Only: true}
}

// apiError is a Vultr error response.
type apiError struct {
	Status     int    `json:"status"`
	Message    string `json:"error"`
	RetryAfter time.Duration
}

func (e *apiError) Error() string { return fmt.Sprintf("vultr: %d: %s", e.Status, e.Message) }

func (p *Provider) do(ctx context.Context, method, path string, body, out any) error {
	var r io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		r = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, baseURL+path, r)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+p.key)
	req.Header.Set("Accept", "application/json")
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := p.client.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	b, err := io.ReadAll(res.Body)
	if err != nil {
		return err
	}
	if res.StatusCode >= 300 {
		e := &apiError{Status: res.StatusCode}
		if json.Unmarshal(b, e) != nil || e.Message == "" {
			e.Message = strings.TrimSpace(string(b))
		}
		e.Status = res.StatusCode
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

// all lists every element of a paged collection.
func all[T any](ctx context.Context, p *Provider, path, field string) ([]T, error) {
	var items []T
	sep := "?"
	if strings.Contains(path, "?") {
		sep = "&"
	}
	cursor := ""
	for {
		page := path + sep + "per_page=500"
		if cursor != "" {
			page += "&cursor=" + url.QueryEscape(cursor)
		}
		var res map[string]json.RawMessage
		if err := p.do(ctx, http.MethodGet, page, nil, &res); err != nil {
			return nil, err
		}
		var batch []T
		if err := json.Unmarshal(res[field], &batch); err != nil {
			return nil, fmt.Errorf("%s: %w", path, err)
		}
		items = append(items, batch...)
		var meta govultr.Meta
		if err := json.Unmarshal(res["meta"], &meta); err != nil || meta.Links == nil || meta.Links.Next == "" {
			return items, nil
		}
		cursor = meta.Links.Next
	}
}

// plan is a /plans entry.
type plan struct {
	ID             string           `json:"id"`
	VCPUCount      int              `json:"vcpu_count"`
	RAM            int              `json:"ram"`
	Disk           int              `json:"disk"`
	DiskCount      int              `json:"disk_count"`
	Bandwidth      uint64           `json:"bandwidth"`
	LinkSpeed      int              `json:"link_speed"` // advertised, in Gbit/s; 0 if unpublished
	MonthlyCost    float64          `json:"monthly_cost"`
	HourlyCost     float64          `json:"hourly_cost"`
	Type           string           `json:"type"`
	CPUVendor      string           `json:"cpu_vendor"`
	GPUBrand       string           `json:"gpu_brand"`
	DeployOnDemand bool             `json:"deploy_ondemand"`
	Locations      []string         `json:"locations"`
	LocationCost   map[string]price `json:"location_cost"`
}

type price struct {
	MonthlyCost float64 `json:"monthly_cost"`
	HourlyCost  float64 `json:"hourly_cost"`
}

// at is the plan's price in a region.
func (pl *plan) at(region string) price {
	if c, ok := pl.LocationCost[region]; ok {
		return c
	}
	return price{MonthlyCost: pl.MonthlyCost, HourlyCost: pl.HourlyCost}
}

// cloudPlans are the plans of virtual instances, without GPUs.
func (p *Provider) cloudPlans(ctx context.Context) ([]plan, error) {
	plans, err := all[plan](ctx, p, "/plans?type=all", "plans")
	if err != nil {
		return nil, err
	}
	return slices.DeleteFunc(plans, func(pl plan) bool {
		return !pl.DeployOnDemand || pl.GPUBrand != "" && pl.GPUBrand != "none" || len(pl.Locations) == 0
	}), nil
}

func (p *Provider) bandwidth(ctx context.Context) (*govultr.AccountBandwidth, error) {
	var res struct {
		Bandwidth govultr.AccountBandwidth `json:"bandwidth"`
	}
	if err := p.do(ctx, http.MethodGet, "/account/bandwidth", nil, &res); err != nil {
		return nil, err
	}
	return &res.Bandwidth, nil
}

func overagePerGB(b *govultr.AccountBandwidth) cloud.Money {
	return cloud.Money{Amount: round(b.CurrentMonthToDate.OverageUnitCost) * 1e9 / gib, Currency: currency}
}

func (p *Provider) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c := &cloud.Catalog{AsOf: p.now()}
	regions, err := all[govultr.Region](ctx, p, "/regions", "regions")
	if err != nil {
		return nil, err
	}
	located := map[string]bool{}
	for _, r := range regions {
		ll, ok := coords[r.ID]
		if !ok {
			continue
		}
		located[r.ID] = true
		c.Locations = append(c.Locations, cloud.Location{
			ID:      r.ID,
			Country: r.Country,
			City:    r.City,
			Lat:     ll[0],
			Lng:     ll[1],
			Zone:    r.ID,
		})
	}
	plans, err := p.cloudPlans(ctx)
	if err != nil {
		return nil, err
	}
	bw, err := p.bandwidth(ctx)
	if err != nil {
		return nil, err
	}
	overage := overagePerGB(bw)
	for _, pl := range plans {
		c.Plans = append(c.Plans, cloud.Plan{
			ID:           pl.ID,
			Kind:         cloud.KindCloud,
			CPUs:         pl.VCPUCount,
			DedicatedCPU: pl.Type == "voc",
			Arch:         "amd64",
			MemoryMiB:    pl.RAM,
			DiskGB:       pl.Disk * max(pl.DiskCount, 1),
			NICMbps:      pl.LinkSpeed * 1000,
		})
		for _, region := range pl.Locations {
			if !located[region] {
				continue
			}
			pr := pl.at(region)
			c.Offers = append(c.Offers, cloud.Offer{
				Plan:     pl.ID,
				Location: region,
				Terms: []cloud.Term{{
					Name:       hourly,
					Rate:       cloud.Money{Amount: pr.HourlyCost, Currency: currency},
					Increment:  time.Hour,
					Cap:        &cloud.Money{Amount: pr.MonthlyCost, Currency: currency},
					Commitment: time.Hour,
				}},
				Traffic: cloud.Traffic{
					Metered:      true,
					Pool:         cloud.PoolAccount,
					Included:     pl.Bandwidth * gib,
					Prorated:     true,
					OveragePerGB: overage,
				},
			})
		}
	}
	return c, nil
}

func (p *Provider) Availability(ctx context.Context) (*cloud.Availability, error) {
	a := &cloud.Availability{AsOf: p.now()}
	plans, err := p.cloudPlans(ctx)
	if err != nil {
		return nil, err
	}
	offered := map[cloud.PlanAt]bool{}
	regions := map[string]bool{}
	for _, pl := range plans {
		for _, r := range pl.Locations {
			if _, ok := coords[r]; ok {
				offered[cloud.PlanAt{Plan: pl.ID, Location: r}] = true
				regions[r] = true
			}
		}
	}
	for _, r := range slices.Sorted(maps.Keys(regions)) {
		var av govultr.PlanAvailability
		if err := p.do(ctx, http.MethodGet, "/regions/"+url.PathEscape(r)+"/availability", nil, &av); err != nil {
			return nil, err
		}
		for _, id := range av.AvailablePlans {
			if at := (cloud.PlanAt{Plan: id, Location: r}); offered[at] {
				a.Orderable = append(a.Orderable, at)
			}
		}
	}
	if len(p.quotas) > 0 {
		nodes, err := p.List(ctx)
		if err != nil {
			return nil, err
		}
		var cps []cloud.Plan
		for _, pl := range plans {
			cps = append(cps, cloud.Plan{ID: pl.ID, CPUs: pl.VCPUCount, MemoryMiB: pl.RAM})
		}
		a.Quotas = cloud.ConfigQuotas(p.quotas, nodes, cps)
	}
	return a, nil
}

func (p *Provider) Usage(ctx context.Context) (*cloud.Usage, error) {
	now := p.now()
	bw, err := p.bandwidth(ctx)
	if err != nil {
		return nil, err
	}
	u := &cloud.Usage{AsOf: now}
	if u.PeriodStart, err = unix(bw.CurrentMonthToDate.TimestampStart); err != nil {
		return nil, err
	}
	if u.PeriodEnd, err = unix(bw.CurrentMonthProjected.TimestampEnd); err != nil {
		return nil, err
	}
	m := bw.CurrentMonthToDate
	credits := uint64(m.InstanceBandwidthCredits + m.FreeBandwidthCredits + m.PurchasedBandwidthCredits)
	u.Pools = []cloud.TrafficPool{{
		Scope:        cloud.PoolAccount,
		Included:     credits * gib,
		Used:         uint64(m.GBOut) * gib,
		OveragePerGB: overagePerGB(bw),
	}}

	var account struct {
		Account govultr.Account `json:"account"`
	}
	if err := p.do(ctx, http.MethodGet, "/account", nil, &account); err != nil {
		return nil, err
	}
	u.Accrued = &cloud.Money{Amount: round(account.Account.PendingCharges), Currency: currency}
	// Vultr shows credit as a negative balance.
	u.Balance = &cloud.Money{Amount: -round(account.Account.Balance), Currency: currency}

	instances, err := all[govultr.Instance](ctx, p, "/instances", "instances")
	if err != nil {
		return nil, err
	}
	for _, in := range instances {
		var b govultr.Bandwidth
		if err := p.do(ctx, http.MethodGet, "/instances/"+url.PathEscape(in.ID)+"/bandwidth", nil, &b); err != nil {
			return nil, err
		}
		nu := cloud.NodeUsage{Node: in.ID}
		for day, d := range b.Bandwidth {
			t, err := time.Parse(time.DateOnly, day)
			if err != nil || t.Before(u.PeriodStart) {
				continue
			}
			nu.EgressBytes += uint64(d.OutgoingBytes)
			nu.IngressBytes += uint64(d.IncomingBytes)
		}
		u.Nodes = append(u.Nodes, nu)
	}
	return u, nil
}

// round drops the float32 noise of Vultr's money fields.
func round(f float32) float64 {
	return math.Round(float64(f)*1e6) / 1e6
}

func unix(s string) (time.Time, error) {
	n, err := strconv.ParseInt(s, 10, 64)
	if err != nil {
		return time.Time{}, fmt.Errorf("timestamp %q: %w", s, err)
	}
	return time.Unix(n, 0).UTC(), nil
}

// planPrices are plan prices by region, kept for planTTL.
func (p *Provider) planPrices(ctx context.Context) (map[cloud.PlanAt]price, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.prices != nil && p.now().Sub(p.pricedAt) < planTTL {
		return p.prices, nil
	}
	plans, err := all[plan](ctx, p, "/plans?type=all", "plans")
	if err != nil {
		return nil, err
	}
	prices := map[cloud.PlanAt]price{}
	for _, pl := range plans {
		for _, r := range pl.Locations {
			prices[cloud.PlanAt{Plan: pl.ID, Location: r}] = pl.at(r)
		}
	}
	p.prices, p.pricedAt = prices, p.now()
	return prices, nil
}

func (p *Provider) List(ctx context.Context) ([]*cloud.Node, error) {
	return p.list(ctx, "/instances")
}

func (p *Provider) list(ctx context.Context, path string) ([]*cloud.Node, error) {
	instances, err := all[govultr.Instance](ctx, p, path, "instances")
	if err != nil {
		return nil, err
	}
	prices, err := p.planPrices(ctx)
	if err != nil {
		return nil, err
	}
	nodes := make([]*cloud.Node, 0, len(instances))
	for i := range instances {
		nodes = append(nodes, p.node(&instances[i], prices))
	}
	return nodes, nil
}

func (p *Provider) instance(ctx context.Context, id string) (*govultr.Instance, error) {
	var res struct {
		Instance govultr.Instance `json:"instance"`
	}
	if err := p.do(ctx, http.MethodGet, "/instances/"+url.PathEscape(id), nil, &res); err != nil {
		return nil, err
	}
	return &res.Instance, nil
}

func (p *Provider) Get(ctx context.Context, id string) (*cloud.Node, error) {
	in, err := p.instance(ctx, id)
	if err != nil {
		return nil, err
	}
	prices, err := p.planPrices(ctx)
	if err != nil {
		return nil, err
	}
	return p.node(in, prices), nil
}

func (p *Provider) managedInstance(ctx context.Context, id string) (*govultr.Instance, error) {
	in, err := p.instance(ctx, id)
	if err != nil {
		return nil, err
	}
	if !slices.Contains(in.Tags, managedTag) {
		return nil, fmt.Errorf("instance %s: %w", id, cloud.ErrUnmanaged)
	}
	return in, nil
}

func (p *Provider) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	if spec.Term != "" && spec.Term != hourly {
		return nil, fmt.Errorf("term %q: %w", spec.Term, cloud.ErrUnsupported)
	}
	existing, err := p.list(ctx, "/instances?label="+url.QueryEscape(spec.Name))
	if err != nil {
		return nil, err
	}
	for _, n := range existing {
		if n.Name == spec.Name {
			return n, cloud.ErrExists
		}
	}
	osID, err := p.osID(ctx, spec.Image)
	if err != nil {
		return nil, err
	}
	keys, err := p.sshKeys(ctx, spec.SSHKeys)
	if err != nil {
		return nil, err
	}
	req := govultr.InstanceCreateReq{
		Region:          spec.Location,
		Plan:            spec.Plan,
		Label:           spec.Name,
		Hostname:        spec.Name,
		Tags:            tags(spec.Labels),
		OSID:            osID,
		SSHKeys:         keys,
		EnableIPv6:      new(true),
		ActivationEmail: new(false),
	}
	if spec.NoIPv4 {
		req.DisablePublicIPv4 = new(true)
	}
	if len(spec.UserData) > 0 {
		req.UserData = base64.StdEncoding.EncodeToString(spec.UserData)
	}
	if spec.Firewall != "" {
		if req.FirewallGroupID, err = p.firewall(ctx, spec.Firewall); err != nil {
			return nil, err
		}
	}
	var res struct {
		Instance govultr.Instance `json:"instance"`
	}
	if err := p.do(ctx, http.MethodPost, "/instances", req, &res); err != nil {
		return nil, err
	}
	prices, err := p.planPrices(ctx)
	if err != nil {
		return nil, err
	}
	return p.node(&res.Instance, prices), nil
}

func tags(labels map[string]string) []string {
	t := []string{managedTag}
	for k, v := range labels {
		t = append(t, k+"="+v)
	}
	slices.Sort(t)
	return t
}

func (p *Provider) osID(ctx context.Context, image string) (int, error) {
	if image == "" {
		image = cloud.DefaultImage
	}
	name, ok := images[image]
	if !ok {
		name = image
	}
	oses, err := all[govultr.OS](ctx, p, "/os", "os")
	if err != nil {
		return 0, err
	}
	for _, o := range oses {
		if o.Name == name {
			return o.ID, nil
		}
	}
	return 0, fmt.Errorf("image %s: %w", image, cloud.ErrNotFound)
}

// sshKeys finds or adds each authorized key, matching on type and key data.
func (p *Provider) sshKeys(ctx context.Context, authorized []string) ([]string, error) {
	if len(authorized) == 0 {
		return nil, nil
	}
	existing, err := all[govultr.SSHKey](ctx, p, "/ssh-keys", "ssh_keys")
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, a := range authorized {
		id := keyID(a)
		i := slices.IndexFunc(existing, func(k govultr.SSHKey) bool { return keyID(k.SSHKey) == id })
		if i >= 0 {
			ids = append(ids, existing[i].ID)
			continue
		}
		sum := sha256.Sum256([]byte(id))
		var res struct {
			SSHKey govultr.SSHKey `json:"ssh_key"`
		}
		req := govultr.SSHKeyReq{Name: "strims-" + hex.EncodeToString(sum[:6]), SSHKey: a}
		if err := p.do(ctx, http.MethodPost, "/ssh-keys", req, &res); err != nil {
			return nil, err
		}
		ids = append(ids, res.SSHKey.ID)
	}
	return ids, nil
}

func keyID(authorized string) string {
	f := strings.Fields(authorized)
	if len(f) < 2 {
		return authorized
	}
	return f[0] + " " + f[1]
}

func (p *Provider) firewall(ctx context.Context, description string) (string, error) {
	groups, err := all[govultr.FirewallGroup](ctx, p, "/firewalls", "firewall_groups")
	if err != nil {
		return "", err
	}
	for _, g := range groups {
		if g.Description == description {
			return g.ID, nil
		}
	}
	return "", fmt.Errorf("firewall %s: %w", description, cloud.ErrNotFound)
}

func (p *Provider) SetLabels(ctx context.Context, id string, labels map[string]string) (*cloud.Node, error) {
	if _, err := p.managedInstance(ctx, id); err != nil {
		return nil, err
	}
	req := govultr.InstanceUpdateReq{Tags: tags(labels)}
	if err := p.do(ctx, http.MethodPatch, "/instances/"+url.PathEscape(id), req, nil); err != nil {
		return nil, err
	}
	return p.Get(ctx, id)
}

func (p *Provider) Delete(ctx context.Context, id string) error {
	if _, err := p.managedInstance(ctx, id); err != nil {
		return err
	}
	return p.do(ctx, http.MethodDelete, "/instances/"+url.PathEscape(id), nil, nil)
}

func (p *Provider) node(in *govultr.Instance, prices map[cloud.PlanAt]price) *cloud.Node {
	n := &cloud.Node{
		Provider: p.name,
		ID:       in.ID,
		Name:     in.Label,
		Location: in.Region,
		Plan:     in.Plan,
		State:    state(in),
		Labels:   map[string]string{},
		Managed:  slices.Contains(in.Tags, managedTag),
		Term:     hourly,
	}
	for _, t := range in.Tags {
		if t == managedTag {
			continue
		}
		k, v, _ := strings.Cut(t, "=")
		n.Labels[k] = v
	}
	if a, err := netip.ParseAddr(in.MainIP); err == nil && !a.IsUnspecified() {
		n.IPv4 = []netip.Addr{a}
	}
	if a, err := netip.ParseAddr(in.V6MainIP); err == nil && !a.IsUnspecified() {
		n.IPv6 = []netip.Addr{a}
	}
	if t, err := time.Parse(time.RFC3339, in.DateCreated); err == nil {
		n.CreatedAt = t
		n.PaidThrough = paidThrough(t, prices[cloud.PlanAt{Plan: in.Plan, Location: in.Region}], p.now())
	}
	return n
}

// paidThrough is the end of the started hour since created, or of the month
// once its hours reach the monthly cap.
func paidThrough(created time.Time, pr price, now time.Time) time.Time {
	if now.Before(created) {
		now = created
	}
	end := created.Add(now.Sub(created).Truncate(time.Hour) + time.Hour)
	if pr.HourlyCost <= 0 {
		return end
	}
	utc := now.UTC()
	month := time.Date(utc.Year(), utc.Month(), 1, 0, 0, 0, 0, time.UTC)
	from := created
	if from.Before(month) {
		from = month
	}
	if math.Ceil(end.Sub(from).Hours())*pr.HourlyCost >= pr.MonthlyCost {
		return month.AddDate(0, 1, 0)
	}
	return end
}

func state(in *govultr.Instance) cloud.State {
	switch in.Status {
	case "pending", "resizing":
		return cloud.StateProvisioning
	case "suspended":
		return cloud.StateStopped
	case "active":
		switch {
		case in.PowerStatus == "stopped":
			return cloud.StateStopped
		case in.PowerStatus == "running" && in.ServerStatus == "ok":
			return cloud.StateRunning
		}
		return cloud.StateProvisioning
	}
	return cloud.StateUnknown
}

func wrap(e *apiError) error {
	msg := strings.ToLower(e.Message)
	switch {
	case e.Status == http.StatusNotFound:
		return fmt.Errorf("%w: %w", cloud.ErrNotFound, e)
	case e.Status == http.StatusTooManyRequests:
		return &cloud.RateLimitError{RetryAfter: max(e.RetryAfter, time.Second), Err: e}
	case strings.Contains(msg, "limit"):
		return fmt.Errorf("%w: %w", cloud.ErrQuota, e)
	case strings.Contains(msg, "not available") || strings.Contains(msg, "sold out"):
		return fmt.Errorf("%w: %w", cloud.ErrSoldOut, e)
	}
	return e
}
