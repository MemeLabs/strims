// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package hetzner is the cloud driver for Hetzner Cloud.
package hetzner

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"maps"
	"math"
	"net"
	"net/netip"
	"strconv"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/hetznercloud/hcloud-go/v2/hcloud"
	"gopkg.in/yaml.v3"
)

func init() {
	cloud.Register("hetzner", func(name string, entry *yaml.Node) (cloud.Provider, error) {
		var c struct {
			cloud.Common `yaml:",inline"`
			APIToken     string `yaml:"api_token"`
		}
		if err := cloud.DecodeEntry(entry, &c); err != nil {
			return nil, err
		}
		if c.APIToken == "" {
			return nil, errors.New("api_token is required")
		}
		return New(name, c.Quotas, hcloud.WithToken(c.APIToken)), nil
	})
}

const hourly = "hourly"

// tib is the unit of Hetzner's traffic prices and allowances.
const tib = 1 << 40

// Provider is a Hetzner Cloud project.
type Provider struct {
	name   string
	quotas map[cloud.Resource]int64
	client *hcloud.Client
	now    func() time.Time
}

var _ cloud.Provider = (*Provider)(nil)

// New returns the project opts' token opens; quotas are its limits.
func New(name string, quotas map[cloud.Resource]int64, opts ...hcloud.ClientOption) *Provider {
	opts = append([]hcloud.ClientOption{hcloud.WithApplication("strims-infra", "")}, opts...)
	return &Provider{name: name, quotas: quotas, client: hcloud.NewClient(opts...), now: time.Now}
}

func (p *Provider) Name() string         { return p.name }
func (p *Provider) Vendor() cloud.Vendor { return cloud.Hetzner }

func (p *Provider) Features() cloud.Features {
	return cloud.Features{Labels: true, Firewall: true, PrivateNetwork: true, IPv6Only: true}
}

func (p *Provider) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c := &cloud.Catalog{AsOf: p.now()}
	locations, err := p.client.Location.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	for _, l := range locations {
		c.Locations = append(c.Locations, cloud.Location{
			ID:      l.Name,
			Country: l.Country,
			City:    l.City,
			Lat:     l.Latitude,
			Lng:     l.Longitude,
			Zone:    string(l.NetworkZone),
		})
	}
	types, err := p.client.ServerType.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	pricing, _, err := p.client.Pricing.Get(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	ipv4 := map[string]*cloud.Money{}
	for _, ip := range pricing.PrimaryIPs {
		if ip.Type != "ipv4" {
			continue
		}
		for _, l := range ip.Pricings {
			if m, err := money(l.Monthly.Gross, pricing.Currency); err == nil {
				ipv4[l.Location] = &m
			}
		}
	}
	for _, st := range types {
		c.Plans = append(c.Plans, plan(st))
		for _, l := range st.Locations {
			price, ok := locationPricing(st, l.Location.Name)
			if !ok {
				continue
			}
			o, err := offer(st, price, pricing.Currency)
			if err != nil {
				return nil, fmt.Errorf("server type %s at %s: %w", st.Name, l.Location.Name, err)
			}
			o.IPv4 = ipv4[l.Location.Name]
			if l.Deprecation != nil {
				if !l.Deprecation.UnavailableAfter.After(c.AsOf) {
					continue
				}
				o.UnavailableAfter = l.Deprecation.UnavailableAfter
			}
			c.Offers = append(c.Offers, o)
		}
	}
	return c, nil
}

func plan(st *hcloud.ServerType) cloud.Plan {
	arch := "amd64"
	if st.Architecture == hcloud.ArchitectureARM {
		arch = "arm64"
	}
	return cloud.Plan{
		ID:           st.Name,
		Kind:         cloud.KindCloud,
		CPUs:         st.Cores,
		DedicatedCPU: st.CPUType == hcloud.CPUTypeDedicated,
		Arch:         arch,
		MemoryMiB:    int(st.Memory * 1024),
		DiskGB:       st.Disk,
	}
}

func locationPricing(st *hcloud.ServerType, location string) (hcloud.ServerTypeLocationPricing, bool) {
	for _, pr := range st.Pricings {
		if pr.Location != nil && pr.Location.Name == location {
			return pr, true
		}
	}
	return hcloud.ServerTypeLocationPricing{}, false
}

func offer(st *hcloud.ServerType, pr hcloud.ServerTypeLocationPricing, currency string) (cloud.Offer, error) {
	rate, err := money(pr.Hourly.Gross, currency)
	if err != nil {
		return cloud.Offer{}, err
	}
	capped, err := money(pr.Monthly.Gross, currency)
	if err != nil {
		return cloud.Offer{}, err
	}
	overage, err := money(pr.PerTBTraffic.Gross, currency)
	if err != nil {
		return cloud.Offer{}, err
	}
	overage.Amount = overage.Amount * 1e9 / tib
	return cloud.Offer{
		Plan:     st.Name,
		Location: pr.Location.Name,
		Terms: []cloud.Term{{
			Name:       hourly,
			Rate:       rate,
			Increment:  time.Hour,
			Cap:        &capped,
			Commitment: time.Hour,
		}},
		Traffic: cloud.Traffic{
			Metered:      true,
			Pool:         cloud.PoolNode,
			Included:     pr.IncludedTraffic,
			Prorated:     true,
			OveragePerGB: overage,
		},
	}, nil
}

func money(amount, currency string) (cloud.Money, error) {
	a, err := strconv.ParseFloat(amount, 64)
	if err != nil {
		return cloud.Money{}, err
	}
	return cloud.Money{Amount: a, Currency: currency}, nil
}

func (p *Provider) Availability(ctx context.Context) (*cloud.Availability, error) {
	a := &cloud.Availability{AsOf: p.now()}
	types, err := p.client.ServerType.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	plans := make([]cloud.Plan, 0, len(types))
	for _, st := range types {
		plans = append(plans, plan(st))
		for _, l := range st.Locations {
			if _, priced := locationPricing(st, l.Location.Name); !priced || !l.Available {
				continue
			}
			if l.Deprecation != nil && !l.Deprecation.UnavailableAfter.After(a.AsOf) {
				continue
			}
			a.Orderable = append(a.Orderable, cloud.PlanAt{Plan: st.Name, Location: l.Location.Name})
		}
	}
	if len(p.quotas) > 0 {
		nodes, err := p.List(ctx)
		if err != nil {
			return nil, err
		}
		a.Quotas = cloud.ConfigQuotas(p.quotas, nodes, plans)
	}
	return a, nil
}

func (p *Provider) Usage(ctx context.Context) (*cloud.Usage, error) {
	now := p.now().UTC()
	start := time.Date(now.Year(), now.Month(), 1, 0, 0, 0, 0, time.UTC)
	u := &cloud.Usage{AsOf: now, PeriodStart: start, PeriodEnd: start.AddDate(0, 1, 0)}
	servers, err := p.client.Server.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	pricing, _, err := p.client.Pricing.Get(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	accrued := cloud.Money{Currency: pricing.Currency}
	for _, s := range servers {
		id := strconv.FormatInt(s.ID, 10)
		u.Nodes = append(u.Nodes, cloud.NodeUsage{Node: id, EgressBytes: s.OutgoingTraffic, IngressBytes: s.IngoingTraffic})
		pr, ok := locationPricing(s.ServerType, s.Location.Name)
		if !ok {
			return nil, fmt.Errorf("server %s: no price for %s at %s", id, s.ServerType.Name, s.Location.Name)
		}
		o, err := offer(s.ServerType, pr, pricing.Currency)
		if err != nil {
			return nil, err
		}
		u.Pools = append(u.Pools, cloud.TrafficPool{
			Scope:        cloud.PoolNode,
			Node:         id,
			Included:     s.IncludedTraffic,
			Used:         s.OutgoingTraffic,
			OveragePerGB: o.Traffic.OveragePerGB,
		})
		t := o.Terms[0]
		hours := math.Ceil(now.Sub(later(s.Created, start)).Hours())
		accrued.Amount += min(hours*t.Rate.Amount, t.Cap.Amount)
		if s.OutgoingTraffic > s.IncludedTraffic {
			accrued.Amount += float64(s.OutgoingTraffic-s.IncludedTraffic) / 1e9 * o.Traffic.OveragePerGB.Amount
		}
	}
	u.Accrued = &accrued
	return u, nil
}

func later(a, b time.Time) time.Time {
	if a.After(b) {
		return a
	}
	return b
}

func (p *Provider) List(ctx context.Context) ([]*cloud.Node, error) {
	servers, err := p.client.Server.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	nodes := make([]*cloud.Node, 0, len(servers))
	for _, s := range servers {
		nodes = append(nodes, p.node(s, p.now()))
	}
	return nodes, nil
}

func (p *Provider) Get(ctx context.Context, id string) (*cloud.Node, error) {
	s, err := p.server(ctx, id)
	if err != nil {
		return nil, err
	}
	return p.node(s, p.now()), nil
}

func (p *Provider) server(ctx context.Context, id string) (*hcloud.Server, error) {
	n, err := strconv.ParseInt(id, 10, 64)
	if err != nil {
		return nil, fmt.Errorf("server id %q: %w", id, cloud.ErrNotFound)
	}
	s, _, err := p.client.Server.GetByID(ctx, n)
	if err != nil {
		return nil, wrap(err)
	}
	if s == nil {
		return nil, fmt.Errorf("server %s: %w", id, cloud.ErrNotFound)
	}
	return s, nil
}

func (p *Provider) managedServer(ctx context.Context, id string) (*hcloud.Server, error) {
	s, err := p.server(ctx, id)
	if err != nil {
		return nil, err
	}
	if s.Labels[cloud.ManagedLabel] != "true" {
		return nil, fmt.Errorf("server %s: %w", id, cloud.ErrUnmanaged)
	}
	return s, nil
}

func (p *Provider) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	if spec.Term != "" && spec.Term != hourly {
		return nil, fmt.Errorf("term %q: %w", spec.Term, cloud.ErrUnsupported)
	}
	if s, _, err := p.client.Server.GetByName(ctx, spec.Name); err != nil {
		return nil, wrap(err)
	} else if s != nil {
		return p.node(s, p.now()), cloud.ErrExists
	}
	st, _, err := p.client.ServerType.GetByName(ctx, spec.Plan)
	if err != nil {
		return nil, wrap(err)
	}
	if st == nil {
		return nil, fmt.Errorf("server type %s: %w", spec.Plan, cloud.ErrNotFound)
	}
	imageName := spec.Image
	if imageName == "" {
		imageName = cloud.DefaultImage
	}
	image, _, err := p.client.Image.GetForArchitecture(ctx, imageName, st.Architecture)
	if err != nil {
		return nil, wrap(err)
	}
	if image == nil {
		return nil, fmt.Errorf("image %s for %s: %w", imageName, st.Architecture, cloud.ErrNotFound)
	}
	keys, err := p.sshKeys(ctx, spec.SSHKeys)
	if err != nil {
		return nil, err
	}
	labels := maps.Clone(spec.Labels)
	if labels == nil {
		labels = map[string]string{}
	}
	labels[cloud.ManagedLabel] = "true"
	opts := hcloud.ServerCreateOpts{
		Name:             spec.Name,
		ServerType:       st,
		Image:            image,
		SSHKeys:          keys,
		Location:         &hcloud.Location{Name: spec.Location},
		UserData:         string(spec.UserData),
		StartAfterCreate: new(true),
		Labels:           labels,
		PublicNet:        &hcloud.ServerCreatePublicNet{EnableIPv4: !spec.NoIPv4, EnableIPv6: true},
	}
	if spec.Firewall != "" {
		fw, _, err := p.client.Firewall.GetByName(ctx, spec.Firewall)
		if err != nil {
			return nil, wrap(err)
		}
		if fw == nil {
			return nil, fmt.Errorf("firewall %s: %w", spec.Firewall, cloud.ErrNotFound)
		}
		opts.Firewalls = []*hcloud.ServerCreateFirewall{{Firewall: *fw}}
	}
	res, _, err := p.client.Server.Create(ctx, opts)
	if err != nil {
		return nil, wrap(err)
	}
	return p.node(res.Server, p.now()), nil
}

// sshKeys finds or adds each authorized key, matching on type and key data.
func (p *Provider) sshKeys(ctx context.Context, authorized []string) ([]*hcloud.SSHKey, error) {
	if len(authorized) == 0 {
		return nil, nil
	}
	existing, err := p.client.SSHKey.All(ctx)
	if err != nil {
		return nil, wrap(err)
	}
	var keys []*hcloud.SSHKey
	for _, a := range authorized {
		id := keyID(a)
		i := -1
		for j, k := range existing {
			if keyID(k.PublicKey) == id {
				i = j
			}
		}
		if i >= 0 {
			keys = append(keys, existing[i])
			continue
		}
		sum := sha256.Sum256([]byte(id))
		k, _, err := p.client.SSHKey.Create(ctx, hcloud.SSHKeyCreateOpts{
			Name:      "strims-" + hex.EncodeToString(sum[:6]),
			PublicKey: a,
			Labels:    map[string]string{cloud.ManagedLabel: "true"},
		})
		if err != nil {
			return nil, wrap(err)
		}
		keys = append(keys, k)
	}
	return keys, nil
}

func keyID(authorized string) string {
	f := strings.Fields(authorized)
	if len(f) < 2 {
		return authorized
	}
	return f[0] + " " + f[1]
}

func (p *Provider) SetLabels(ctx context.Context, id string, labels map[string]string) (*cloud.Node, error) {
	s, err := p.managedServer(ctx, id)
	if err != nil {
		return nil, err
	}
	l := maps.Clone(labels)
	if l == nil {
		l = map[string]string{}
	}
	l[cloud.ManagedLabel] = "true"
	s, _, err = p.client.Server.Update(ctx, s, hcloud.ServerUpdateOpts{Labels: l})
	if err != nil {
		return nil, wrap(err)
	}
	return p.node(s, p.now()), nil
}

func (p *Provider) Delete(ctx context.Context, id string) error {
	s, err := p.managedServer(ctx, id)
	if err != nil {
		return err
	}
	_, _, err = p.client.Server.DeleteWithResult(ctx, s)
	return wrap(err)
}

func (p *Provider) node(s *hcloud.Server, now time.Time) *cloud.Node {
	n := &cloud.Node{
		Provider:  p.name,
		ID:        strconv.FormatInt(s.ID, 10),
		Name:      s.Name,
		State:     state(s.Status),
		Labels:    map[string]string{},
		Managed:   s.Labels[cloud.ManagedLabel] == "true",
		CreatedAt: s.Created,
		Term:      hourly,
	}
	for k, v := range s.Labels {
		if k != cloud.ManagedLabel {
			n.Labels[k] = v
		}
	}
	if s.Location != nil {
		n.Location = s.Location.Name
	}
	if s.ServerType != nil {
		n.Plan = s.ServerType.Name
	}
	if a, ok := addr(s.PublicNet.IPv4.IP); ok {
		n.IPv4 = []netip.Addr{a}
	}
	if a, ok := addr(s.PublicNet.IPv6.IP); ok {
		b := a.As16()
		b[15] |= 1
		n.IPv6 = []netip.Addr{netip.AddrFrom16(b)}
	}
	n.PaidThrough = paidThrough(s, now)
	return n
}

// paidThrough is the end of the server's started hour, or of the month once
// its hours reach the monthly cap.
func paidThrough(s *hcloud.Server, now time.Time) time.Time {
	if s.Created.IsZero() {
		return time.Time{}
	}
	now = later(now, s.Created)
	end := s.Created.Add((now.Sub(s.Created).Truncate(time.Hour)) + time.Hour)
	if s.ServerType == nil || s.Location == nil {
		return end
	}
	pr, ok := locationPricing(s.ServerType, s.Location.Name)
	if !ok {
		return end
	}
	rate, err1 := strconv.ParseFloat(pr.Hourly.Gross, 64)
	capped, err2 := strconv.ParseFloat(pr.Monthly.Gross, 64)
	if err1 != nil || err2 != nil {
		return end
	}
	utc := now.UTC()
	month := time.Date(utc.Year(), utc.Month(), 1, 0, 0, 0, 0, time.UTC)
	hours := math.Ceil(end.Sub(later(s.Created, month)).Hours())
	if hours*rate >= capped {
		return month.AddDate(0, 1, 0)
	}
	return end
}

func addr(ip net.IP) (netip.Addr, bool) {
	a, ok := netip.AddrFromSlice(ip)
	if !ok || a.IsUnspecified() {
		return netip.Addr{}, false
	}
	return a.Unmap(), true
}

func state(s hcloud.ServerStatus) cloud.State {
	switch s {
	case hcloud.ServerStatusInitializing, hcloud.ServerStatusStarting, hcloud.ServerStatusMigrating, hcloud.ServerStatusRebuilding:
		return cloud.StateProvisioning
	case hcloud.ServerStatusRunning:
		return cloud.StateRunning
	case hcloud.ServerStatusOff, hcloud.ServerStatusStopping:
		return cloud.StateStopped
	case hcloud.ServerStatusDeleting:
		return cloud.StateDeleting
	}
	return cloud.StateUnknown
}

func wrap(err error) error {
	var e hcloud.Error
	if !errors.As(err, &e) {
		return err
	}
	switch e.Code {
	case hcloud.ErrorCodeNotFound:
		return fmt.Errorf("%w: %w", cloud.ErrNotFound, err)
	case hcloud.ErrorCodeUniquenessError:
		return fmt.Errorf("%w: %w", cloud.ErrExists, err)
	case hcloud.ErrorCodeResourceLimitExceeded:
		return fmt.Errorf("%w: %w", cloud.ErrQuota, err)
	case hcloud.ErrorCodeResourceUnavailable, hcloud.ErrorCodePlacementError:
		return fmt.Errorf("%w: %w", cloud.ErrSoldOut, err)
	case hcloud.ErrorCodeRateLimitExceeded:
		retry := time.Minute
		if r := e.Response(); r != nil && !r.Meta.Ratelimit.Reset.IsZero() {
			retry = max(time.Until(r.Meta.Ratelimit.Reset), time.Second)
		}
		return &cloud.RateLimitError{RetryAfter: retry, Err: err}
	}
	return err
}
