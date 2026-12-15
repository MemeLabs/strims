// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package ovh

import (
	"cmp"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net/http"
	"net/netip"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"golang.org/x/sync/errgroup"
	"gopkg.in/yaml.v3"
)

func init() {
	cloud.Register("ovh-vps", func(name string, entry *yaml.Node) (cloud.Provider, error) {
		var c VPSConfig
		if err := cloud.DecodeEntry(entry, &c); err != nil {
			return nil, err
		}
		return NewVPS(name, c, nil)
	})
}

// VPSConfig is an ovh-vps provider's config entry.
type VPSConfig struct {
	cloud.Common `yaml:",inline"`
	Endpoint     string `yaml:"endpoint"`
	ClientID     string `yaml:"client_id"`
	ClientSecret string `yaml:"client_secret"`
	// Subsidiary is the account's OVH subsidiary, whose catalog prices it;
	// empty is the endpoint's default.
	Subsidiary string `yaml:"subsidiary"`
}

const (
	upfront6  = "upfront6"
	upfront12 = "upfront12"
	// cartPrefix starts the descriptions of the carts that order VPSes and
	// record their orders.
	cartPrefix = "strims/"
	// cancelPrefix starts the description of a cart that records a node's
	// delete before its VPS could be cancelled.
	cancelPrefix = "strims-cancel/"
	// cartTTL is how long a cart lasts; List extends the records of the VPSes
	// it lists.
	cartTTL = 30 * 24 * time.Hour
	// vpsNotice is how long before its expiry a VPS's cancellation must come.
	vpsNotice = 24 * time.Hour
	// maxDisplayName is the longest displayName OVH keeps.
	maxDisplayName = 50
	// stockBatch is the plan codes per stock request.
	stockBatch = 20
	// orderGrace is how long a checked-out cart may wait for its order to
	// show before it counts as failed.
	orderGrace = time.Hour
	// cartTime is a cart's expiry: updates refuse RFC 3339's Z.
	cartTime = "2006-01-02T15:04:05-07:00"
)

// vpsTerms are the terms sold, by the catalog's pricing mode.
var vpsTerms = map[string]string{"default": monthly, upfront6: upfront6, upfront12: upfront12}

// vpsPlan matches the plan codes of the current VPS ranges, Local Zones'
// aside: they have no Anti-DDoS.
var vpsPlan = regexp.MustCompile(`^vps-20\d\d-model\d+(-eu|-ca)?$`)

// datacenters are the VPS datacenters sold, by the catalog's name, with
// the code the stock rules give them. SGP, SYD and YNM are left out: they
// throttle a VPS to 10 Mbps past a monthly quota.
var datacenters = map[string]struct{ site, country, code string }{
	"BHS":          {"BHS", "CA", "ca-east-bhs"},
	"DE":           {"DE", "DE", "eu-west-lim"},
	"EU-SOUTH-MIL": {"MIL", "IT", "eu-south-mil"},
	"EU-WEST-RBX":  {"RBX", "FR", "eu-west-rbx"},
	"GRA":          {"GRA", "FR", "eu-west-gra"},
	"SBG":          {"SBG", "FR", "eu-west-sbg"},
	"UK":           {"UK", "GB", "eu-west-eri"},
	"WAW":          {"WAW", "PL", "eu-central-waw"},
	"US-EAST-VA":   {"US-EAST-VA", "US", "us-east-vin"},
	"US-WEST-OR":   {"US-WEST-OR", "US", "us-west-hil"},
}

// datacenterOf is the catalog's name of a datacenter code; the code itself
// if unknown.
func datacenterOf(code string) string {
	for name, d := range datacenters {
		if d.code == code {
			return name
		}
	}
	return code
}

// VPS is an OVHcloud account's VPSes. A managed VPS's ID is its name: carts
// record its order until it is delivered and rebuilt, and its displayName
// after.
type VPS struct {
	client
	name   string
	quotas map[cloud.Resource]int64

	mu     sync.Mutex
	market *market
	// boots are the specs of the VPSes ordered and not yet rebuilt, by name.
	boots map[string]boot
	// rebuilds are the VPSes rebuilt, by serviceName: the task while it runs,
	// 0 once done.
	rebuilds map[string]int64
	// delivered are the orders' serviceNames.
	delivered map[int64]string
	// placed are the orders' dates.
	placed map[int64]time.Time
	// undetailed are when orders were first seen delivered with no VPS in
	// their details.
	undetailed map[int64]time.Time
}

var _ cloud.Provider = (*VPS)(nil)

// boot is what a delivered VPS is rebuilt with.
type boot struct {
	image, key, script string
}

// NewVPS returns the account c opens. API calls and token requests go
// through base; nil is http.DefaultClient.
func NewVPS(name string, c VPSConfig, base *http.Client) (*VPS, error) {
	cl, err := newClient(c.Endpoint, c.ClientID, c.ClientSecret, c.Subsidiary, base)
	if err != nil {
		return nil, err
	}
	return &VPS{
		client:     cl,
		name:       name,
		quotas:     c.Quotas,
		boots:      map[string]boot{},
		rebuilds:   map[string]int64{},
		delivered:  map[int64]string{},
		placed:     map[int64]time.Time{},
		undetailed: map[int64]time.Time{},
	}, nil
}

func (v *VPS) Name() string             { return v.name }
func (v *VPS) Vendor() cloud.Vendor     { return cloud.OVH }
func (v *VPS) Features() cloud.Features { return cloud.Features{} }

type vpsCatalog struct {
	Locale struct {
		CurrencyCode string `json:"currencyCode"`
	} `json:"locale"`
	Plans    []vpsCatalogPlan `json:"plans"`
	Products []struct {
		Name  string `json:"name"`
		Blobs struct {
			Technical vpsSpecs `json:"technical"`
		} `json:"blobs"`
	} `json:"products"`
	Addons []struct {
		PlanCode string       `json:"planCode"`
		Pricings []vpsPricing `json:"pricings"`
	} `json:"addons"`
}

type vpsCatalogPlan struct {
	PlanCode       string       `json:"planCode"`
	Product        string       `json:"product"`
	Pricings       []vpsPricing `json:"pricings"`
	Configurations []struct {
		Name   string   `json:"name"`
		Values []string `json:"values"`
	} `json:"configurations"`
	AddonFamilies []struct {
		Name      string   `json:"name"`
		Mandatory bool     `json:"mandatory"`
		Addons    []string `json:"addons"`
	} `json:"addonFamilies"`
}

type vpsPricing struct {
	Capacities []string `json:"capacities"`
	Mode       string   `json:"mode"`
	Price      int64    `json:"price"`
	Repeat     struct {
		Min int64 `json:"min"`
	} `json:"repeat"`
	Promotions []struct {
		Duration *int64  `json:"duration"`
		EndDate  *string `json:"endDate"`
		Discount struct {
			Value int64 `json:"value"`
		} `json:"discount"`
	} `json:"promotions"`
}

type vpsSpecs struct {
	CPU struct {
		Cores int `json:"cores"`
	} `json:"cpu"`
	Memory struct {
		Size float64 `json:"size"`
	} `json:"memory"`
	Storage struct {
		Disks []struct {
			Capacity int `json:"capacity"`
		} `json:"disks"`
	} `json:"storage"`
	Bandwidth struct {
		Level int `json:"level"`
	} `json:"bandwidth"`
}

// net is the price less the promotions that never end.
func (x vpsPricing) net() int64 {
	p := x.Price
	for _, pr := range x.Promotions {
		if pr.Duration == nil && pr.EndDate == nil {
			p -= pr.Discount.Value
		}
	}
	return max(p, 0)
}

// vpsPricingOf is the pricing of capacity in mode.
func vpsPricingOf(xs []vpsPricing, capacity, mode string) (vpsPricing, bool) {
	for _, x := range xs {
		if x.Mode == mode && slices.Contains(x.Capacities, capacity) {
			return x, true
		}
	}
	return vpsPricing{}, false
}

// market is the parsed catalog.
type market struct {
	at      time.Time
	catalog cloud.Catalog
	// options are the mandatory options each plan is ordered with, by
	// term: the cheapest of each family.
	options map[string]map[string][]string
	// os are the OS names each plan is ordered with.
	os map[string][]string
}

func (v *VPS) loadMarket(ctx context.Context) (*market, error) {
	v.mu.Lock()
	if v.market != nil && v.now().Sub(v.market.at) < pricesTTL {
		defer v.mu.Unlock()
		return v.market, nil
	}
	v.mu.Unlock()
	var c vpsCatalog
	if err := v.do(ctx, v.public, "GET", "/order/catalog/public/vps?ovhSubsidiary="+v.endpoint.subsidiary, nil, &c); err != nil {
		return nil, err
	}
	m := parseMarket(c, v.now())
	v.mu.Lock()
	v.market = m
	v.mu.Unlock()
	return m, nil
}

func parseMarket(c vpsCatalog, at time.Time) *market {
	m := &market{at: at, catalog: cloud.Catalog{AsOf: at}, options: map[string]map[string][]string{}, os: map[string][]string{}}
	specs := map[string]vpsSpecs{}
	for _, p := range c.Products {
		specs[p.Name] = p.Blobs.Technical
	}
	addons := map[string][]vpsPricing{}
	for _, a := range c.Addons {
		addons[a.PlanCode] = a.Pricings
	}
	money := func(units int64) cloud.Money {
		return cloud.Money{Amount: float64(units) * catalogUnit, Currency: c.Locale.CurrencyCode}
	}
	located := map[string]bool{}
	for _, p := range c.Plans {
		s := specs[p.Product]
		if !vpsPlan.MatchString(p.PlanCode) || s.CPU.Cores <= 0 || s.Memory.Size <= 0 {
			continue
		}
		terms, options := vpsTermsOf(p, addons, money)
		if len(terms) == 0 {
			continue
		}
		var offered bool
		for _, conf := range p.Configurations {
			switch conf.Name {
			case "vps_os":
				m.os[p.PlanCode] = conf.Values
			case "vps_datacenter":
				for _, dc := range conf.Values {
					if _, ok := datacenters[dc]; !ok {
						continue
					}
					offered, located[dc] = true, true
					m.catalog.Offers = append(m.catalog.Offers, cloud.Offer{Plan: p.PlanCode, Location: dc, Terms: slices.Clone(terms)})
				}
			}
		}
		if !offered {
			continue
		}
		disk := 0
		if len(s.Storage.Disks) > 0 {
			disk = s.Storage.Disks[0].Capacity
		}
		m.catalog.Plans = append(m.catalog.Plans, cloud.Plan{
			ID:        p.PlanCode,
			Kind:      cloud.KindCloud,
			CPUs:      s.CPU.Cores,
			Arch:      "amd64",
			MemoryMiB: int(s.Memory.Size * 1024),
			DiskGB:    disk,
			NICMbps:   s.Bandwidth.Level,
		})
		m.options[p.PlanCode] = options
	}
	for _, dc := range slices.Sorted(maps.Keys(located)) {
		d := datacenters[dc]
		s := sites[d.site]
		m.catalog.Locations = append(m.catalog.Locations, cloud.Location{ID: dc, Country: d.country, City: s.city, Lat: s.lat, Lng: s.lng})
	}
	return m
}

// vpsTermsOf are a plan's terms, shortest first, with the options each is
// ordered with. A term's price includes the cheapest option of each
// mandatory family.
func vpsTermsOf(p vpsCatalogPlan, addons map[string][]vpsPricing, money func(int64) cloud.Money) ([]cloud.Term, map[string][]string) {
	var terms []cloud.Term
	options := map[string][]string{}
	for _, x := range p.Pricings {
		name, ok := vpsTerms[x.Mode]
		if !ok || !slices.Contains(x.Capacities, "renew") {
			continue
		}
		rate, setup := x.net(), int64(0)
		if in, ok := vpsPricingOf(p.Pricings, "installation", x.Mode); ok {
			setup = in.net()
		}
		var opts []string
		complete := true
		for _, f := range p.AddonFamilies {
			if !f.Mandatory {
				continue
			}
			best, bestRate, bestSetup := "", int64(0), int64(0)
			for _, a := range f.Addons {
				if strings.Contains(a, "-windows") || strings.Contains(a, "-storage-remote") {
					// Linux on local storage, which the stock counts.
					continue
				}
				r, ok := vpsPricingOf(addons[a], "renew", x.Mode)
				if !ok || best != "" && (r.net() > bestRate || r.net() == bestRate && a > best) {
					continue
				}
				best, bestRate, bestSetup = a, r.net(), 0
				if in, ok := vpsPricingOf(addons[a], "installation", x.Mode); ok {
					bestSetup = in.net()
				}
			}
			if best == "" {
				complete = false
				break
			}
			rate += bestRate
			setup += bestSetup
			opts = append(opts, best)
		}
		if !complete {
			continue
		}
		months := max(x.Repeat.Min, 1)
		inc := time.Duration(months) * cloud.Month
		terms = append(terms, cloud.Term{
			Name:       name,
			Rate:       money(rate * months),
			Increment:  inc,
			Commitment: inc,
			Setup:      money(setup),
			Notice:     vpsNotice,
		})
		options[name] = opts
	}
	slices.SortStableFunc(terms, func(a, b cloud.Term) int { return cmp.Compare(a.Increment, b.Increment) })
	return terms, options
}

// modeOf is a term's pricing mode.
func modeOf(term string) string {
	for mode, t := range vpsTerms {
		if t == term {
			return mode
		}
	}
	return ""
}

func (v *VPS) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	m, err := v.loadMarket(ctx)
	if err != nil {
		return nil, err
	}
	c := m.catalog
	c.AsOf = v.now()
	c.Locations = slices.Clone(c.Locations)
	c.Plans = slices.Clone(c.Plans)
	c.Offers = slices.Clone(c.Offers)
	for i := range c.Offers {
		c.Offers[i].Terms = slices.Clone(c.Offers[i].Terms)
	}
	return &c, nil
}

type stockRules struct {
	Models []struct {
		PlanCode    string `json:"planCode"`
		Datacenters []struct {
			Datacenter    string `json:"datacenter"`
			LinuxStatus   string `json:"linuxStatus"`
			RemoteStorage bool   `json:"remoteStorage"`
		} `json:"datacenters"`
	} `json:"models"`
}

// stock is the offers with Linux stock on local storage, which they're
// ordered with.
func (v *VPS) stock(ctx context.Context, m *market) (map[cloud.PlanAt]bool, error) {
	codes := make([]string, 0, len(m.catalog.Plans))
	for _, p := range m.catalog.Plans {
		codes = append(codes, p.ID)
	}
	out := map[cloud.PlanAt]bool{}
	for batch := range slices.Chunk(codes, stockBatch) {
		var r stockRules
		path := "/vps/order/rule/datacenter/aggregated?ovhSubsidiary=" + v.endpoint.subsidiary + "&planCodes=" + strings.Join(batch, ",")
		if err := v.do(ctx, v.public, "GET", path, nil, &r); err != nil {
			return nil, err
		}
		for _, md := range r.Models {
			for _, d := range md.Datacenters {
				if d.LinuxStatus == "available" && !d.RemoteStorage {
					out[cloud.PlanAt{Plan: md.PlanCode, Location: d.Datacenter}] = true
				}
			}
		}
	}
	return out, nil
}

func (v *VPS) Availability(ctx context.Context) (*cloud.Availability, error) {
	a := &cloud.Availability{AsOf: v.now()}
	m, err := v.loadMarket(ctx)
	if err != nil {
		return nil, err
	}
	stock, err := v.stock(ctx, m)
	if err != nil {
		return nil, err
	}
	for _, o := range m.catalog.Offers {
		if at := (cloud.PlanAt{Plan: o.Plan, Location: o.Location}); stock[at] {
			a.Orderable = append(a.Orderable, at)
		}
	}
	if len(v.quotas) > 0 {
		nodes, err := v.List(ctx)
		if err != nil {
			return nil, err
		}
		a.Quotas = cloud.ConfigQuotas(v.quotas, nodes, m.catalog.Plans)
	}
	return a, nil
}

// Usage is the calendar month's: VPS traffic is unmetered.
func (v *VPS) Usage(context.Context) (*cloud.Usage, error) {
	now := v.now().UTC()
	start := time.Date(now.Year(), now.Month(), 1, 0, 0, 0, 0, time.UTC)
	return &cloud.Usage{AsOf: now, PeriodStart: start, PeriodEnd: start.AddDate(0, 1, 0)}, nil
}

type vpsResource struct {
	Name        string `json:"name"`
	DisplayName string `json:"displayName"`
	State       string `json:"state"`
	Model       struct {
		Name string `json:"name"`
	} `json:"model"`
}

type serviceInfos struct {
	Creation    string  `json:"creation"`
	Expiration  string  `json:"expiration"`
	EngagedUpTo *string `json:"engagedUpTo"`
	Renew       *renew  `json:"renew"`
}

type renew struct {
	Automatic          bool   `json:"automatic"`
	DeleteAtExpiration bool   `json:"deleteAtExpiration"`
	Forced             bool   `json:"forced"`
	ManualPayment      *bool  `json:"manualPayment,omitempty"`
	Period             *int64 `json:"period,omitempty"`
}

// vpsState is a VPS as the API shows it.
type vpsState struct {
	sn         string
	res        vpsResource
	info       serviceInfos
	ips        []string
	datacenter string
	// rebuild is the state of its rebuild task while one is in flight.
	rebuild string
}

// statusExpired is OVH's status for a service past its expiry.
const statusExpired = 460

// gone is whether err is OVH's answer for a service that is no more.
func gone(err error) bool {
	var e *apiError
	return errors.Is(err, cloud.ErrNotFound) || errors.As(err, &e) && e.Status == statusExpired
}

// loadVPS reads a VPS; on an error past its first read, what it read.
func (v *VPS) loadVPS(ctx context.Context, sn string) (*vpsState, error) {
	s := &vpsState{sn: sn}
	path := "/vps/" + url.PathEscape(sn)
	if err := v.call(ctx, "GET", path, nil, &s.res); err != nil {
		return nil, err
	}
	if err := v.call(ctx, "GET", path+"/serviceInfos", nil, &s.info); err != nil {
		return s, err
	}
	if err := v.call(ctx, "GET", path+"/ips", nil, &s.ips); err != nil {
		return s, err
	}
	var dc struct {
		Name string `json:"name"`
	}
	if err := v.call(ctx, "GET", path+"/datacenter", nil, &dc); err != nil {
		return s, err
	}
	s.datacenter = dc.Name
	v.mu.Lock()
	task, ok := v.rebuilds[sn]
	v.mu.Unlock()
	if ok && task != 0 {
		var t struct {
			State string `json:"state"`
		}
		err := v.call(ctx, "GET", path+"/tasks/"+strconv.FormatInt(task, 10), nil, &t)
		switch {
		case errors.Is(err, cloud.ErrNotFound):
			t.State = "done"
		case err != nil:
			return s, err
		}
		s.rebuild = t.State
		if t.State == "done" {
			v.mu.Lock()
			v.rebuilds[sn] = 0
			v.mu.Unlock()
		}
	}
	return s, nil
}

type cart struct {
	CartID      string    `json:"cartId"`
	Description string    `json:"description"`
	Expire      time.Time `json:"expire"`
	ReadOnly    bool      `json:"readOnly"`
}

// record is what a cart's description says of an order: the cart that
// orders has no order ID, the record made after checkout has it.
type record struct {
	name, plan, location, term string
	order                      int64
}

func (r record) description() string {
	d := cartPrefix + strings.Join([]string{r.name, r.plan, r.location, r.term}, "/")
	if r.order != 0 {
		d += "/" + strconv.FormatInt(r.order, 10)
	}
	return d
}

func parseRecord(d string) (record, bool) {
	rest, ok := strings.CutPrefix(d, cartPrefix)
	if !ok {
		return record{}, false
	}
	f := strings.Split(rest, "/")
	if len(f) != 4 && len(f) != 5 || f[0] == "" {
		return record{}, false
	}
	r := record{name: f[0], plan: f[1], location: f[2], term: f[3]}
	if len(f) == 5 {
		n, err := strconv.ParseInt(f[4], 10, 64)
		if err != nil || n <= 0 {
			return record{}, false
		}
		r.order = n
	}
	return r, true
}

// ordering is a name's order as its carts tell it.
type ordering struct {
	rec record
	// ordering is the cart that orders; records are those made after
	// checkout.
	ordering *cart
	records  []cart
	// created is when the order's first cart was made.
	created time.Time
	// claims are the orders its records name; rec's is the oldest.
	claims []int64
	// cancels record its node's delete, to cancel its VPS once delivered.
	cancels []cart
}

func (o *ordering) carts() []cart {
	cs := slices.Concat(o.records, o.cancels)
	if o.ordering != nil {
		cs = append(cs, *o.ordering)
	}
	return cs
}

// orderings are the account's orders of VPSes, by name.
func (v *VPS) orderings(ctx context.Context) (map[string]*ordering, error) {
	var ids []string
	if err := v.call(ctx, "GET", "/order/cart", nil, &ids); err != nil {
		return nil, err
	}
	cs := make([]cart, len(ids))
	g, gctx := errgroup.WithContext(ctx)
	g.SetLimit(8)
	for i, id := range ids {
		g.Go(func() error {
			err := v.call(gctx, "GET", "/order/cart/"+url.PathEscape(id), nil, &cs[i])
			if errors.Is(err, cloud.ErrNotFound) {
				return nil
			}
			return err
		})
	}
	if err := g.Wait(); err != nil {
		return nil, err
	}
	out := map[string]*ordering{}
	cancels := map[string][]cart{}
	for _, c := range cs {
		if name, ok := strings.CutPrefix(c.Description, cancelPrefix); ok && name != "" {
			cancels[name] = append(cancels[name], c)
			continue
		}
		r, ok := parseRecord(c.Description)
		if !ok {
			continue
		}
		o := out[r.name]
		if o == nil {
			o = &ordering{rec: r}
			o.rec.order = 0
			out[r.name] = o
		}
		if created := c.Expire.Add(-cartTTL); o.created.IsZero() || created.Before(o.created) {
			o.created = created
		}
		if r.order == 0 {
			o.ordering = &c
			continue
		}
		if o.rec.order == 0 || r.order < o.rec.order {
			o.rec.order = r.order
		}
		o.claims = append(o.claims, r.order)
		o.records = append(o.records, c)
	}
	for name, cs := range cancels {
		if out[name] == nil {
			out[name] = &ordering{rec: record{name: name}}
		}
		out[name].cancels = cs
	}
	return out, nil
}

// newCart makes a cart described so, assigned to the account: only those
// list.
func (v *VPS) newCart(ctx context.Context, description string) (cart, error) {
	var c cart
	err := v.call(ctx, "POST", "/order/cart", map[string]any{
		"ovhSubsidiary": v.endpoint.subsidiary,
		"description":   description,
		"expire":        v.now().Add(cartTTL).UTC().Format(cartTime),
	}, &c)
	if err != nil {
		return c, err
	}
	if err := v.call(ctx, "POST", "/order/cart/"+url.PathEscape(c.CartID)+"/assign", nil, nil); err != nil {
		v.dropCarts(context.WithoutCancel(ctx), []cart{c})
		return c, err
	}
	return c, nil
}

func (v *VPS) dropCarts(ctx context.Context, cs []cart) error {
	for _, c := range cs {
		if err := v.call(ctx, "DELETE", "/order/cart/"+url.PathEscape(c.CartID), nil, nil); err != nil && !errors.Is(err, cloud.ErrNotFound) {
			return err
		}
	}
	return nil
}

// keep extends o's records past cartTTL from now once half of it is gone.
func (v *VPS) keep(ctx context.Context, o *ordering) error {
	for _, c := range o.records {
		if c.Expire.Sub(v.now()) > cartTTL/2 {
			continue
		}
		err := v.call(ctx, "PUT", "/order/cart/"+url.PathEscape(c.CartID), map[string]any{
			"expire": v.now().Add(cartTTL).UTC().Format(cartTime),
		}, nil)
		if err != nil && !errors.Is(err, cloud.ErrNotFound) {
			return err
		}
	}
	return nil
}

type orderDetail struct {
	Domain string `json:"domain"`
}

type itemDetail struct {
	Order struct {
		Plan struct {
			Code string `json:"code"`
		} `json:"plan"`
		Configurations []struct {
			Label string `json:"label"`
			Value string `json:"value"`
		} `json:"configurations"`
	} `json:"order"`
}

func (v *VPS) orderDetails(ctx context.Context, order int64) (string, []int64, error) {
	path := "/me/order/" + strconv.FormatInt(order, 10) + "/details"
	var ids []int64
	err := v.call(ctx, "GET", path, nil, &ids)
	return path, ids, err
}

// placedAt is when an order was placed; zero if OVH has no such order.
func (v *VPS) placedAt(ctx context.Context, order int64) (time.Time, error) {
	v.mu.Lock()
	t, ok := v.placed[order]
	v.mu.Unlock()
	if ok {
		return t, nil
	}
	var o struct {
		Date time.Time `json:"date"`
	}
	err := v.call(ctx, "GET", "/me/order/"+strconv.FormatInt(order, 10), nil, &o)
	if gone(err) {
		return time.Time{}, nil
	}
	if err != nil {
		return time.Time{}, err
	}
	v.mu.Lock()
	v.placed[order] = o.Date
	v.mu.Unlock()
	return o.Date, nil
}

// recoverOrder finds the order of a cart checked out without a record: the
// oldest order since the cart of its plan at its location that no record
// claims. It writes the record.
func (v *VPS) recoverOrder(ctx context.Context, o *ordering, claimed map[int64]bool) (int64, error) {
	var ids []int64
	from := o.created.Add(-time.Minute)
	if err := v.call(ctx, "GET", "/me/order?date.from="+url.QueryEscape(from.UTC().Format(time.RFC3339)), nil, &ids); err != nil {
		return 0, err
	}
	// The US API ignores date.from: back from the newest to the cart.
	slices.Sort(ids)
	var since []int64
	for _, id := range slices.Backward(ids) {
		at, err := v.placedAt(ctx, id)
		if err != nil {
			return 0, err
		}
		if at.IsZero() {
			continue
		}
		if at.Before(from) {
			break
		}
		since = append(since, id)
	}
	slices.Reverse(since)
	for _, id := range since {
		if claimed[id] {
			continue
		}
		path, ds, err := v.orderDetails(ctx, id)
		if gone(err) {
			continue
		}
		if err != nil {
			return 0, err
		}
		for _, d := range ds {
			var it itemDetail
			err := v.call(ctx, "GET", path+"/"+strconv.FormatInt(d, 10)+"/extension", nil, &it)
			if gone(err) {
				continue
			}
			if err != nil {
				return 0, err
			}
			if it.Order.Plan.Code != o.rec.plan {
				continue
			}
			for _, c := range it.Order.Configurations {
				if c.Label == "vps_datacenter" && c.Value == o.rec.location {
					r := o.rec
					r.order = id
					rc, err := v.newCart(ctx, r.description())
					if err != nil {
						return 0, err
					}
					o.rec.order = id
					o.records = append(o.records, rc)
					return id, nil
				}
			}
		}
	}
	return 0, nil
}

// deliveredAs is a delivered order's serviceName; empty while its details
// show none.
func (v *VPS) deliveredAs(ctx context.Context, order int64) (string, error) {
	v.mu.Lock()
	sn, ok := v.delivered[order]
	v.mu.Unlock()
	if ok {
		return sn, nil
	}
	path, ds, err := v.orderDetails(ctx, order)
	if err != nil {
		return "", err
	}
	for _, d := range ds {
		var od orderDetail
		err := v.call(ctx, "GET", path+"/"+strconv.FormatInt(d, 10), nil, &od)
		if gone(err) {
			continue
		}
		if err != nil {
			return "", err
		}
		if strings.HasPrefix(od.Domain, "vps") && strings.Contains(od.Domain, ".") {
			v.mu.Lock()
			v.delivered[order] = od.Domain
			v.mu.Unlock()
			return od.Domain, nil
		}
	}
	return "", nil
}

// listed is a node and what acts on it.
type listed struct {
	node *cloud.Node
	vps  *vpsState
	ord  *ordering
	// spent is an order OVH cancelled: its carts can go.
	spent bool
}

func (v *VPS) List(ctx context.Context) ([]*cloud.Node, error) {
	ls, err := v.list(ctx)
	if err != nil {
		return nil, err
	}
	nodes := make([]*cloud.Node, len(ls))
	for i, l := range ls {
		nodes[i] = l.node
	}
	return nodes, nil
}

func (v *VPS) Get(ctx context.Context, id string) (*cloud.Node, error) {
	l, err := v.find(ctx, id)
	if err != nil {
		return nil, err
	}
	return l.node, nil
}

func (v *VPS) find(ctx context.Context, id string) (*listed, error) {
	ls, err := v.list(ctx)
	if err != nil {
		return nil, err
	}
	for _, l := range ls {
		if l.node.ID == id {
			return l, nil
		}
	}
	return nil, fmt.Errorf("vps %s: %w", id, cloud.ErrNotFound)
}

// list reads the account's VPSes and orders, and moves each order on: it
// boots a delivered VPS whose spec it holds, cancels one deleted before
// delivery, and records an order whose record is missing.
func (v *VPS) list(ctx context.Context) ([]*listed, error) {
	var sns []string
	if err := v.call(ctx, "GET", "/vps", nil, &sns); err != nil {
		return nil, err
	}
	vs := make([]*vpsState, len(sns))
	g, gctx := errgroup.WithContext(ctx)
	g.SetLimit(8)
	for i, sn := range sns {
		g.Go(func() error {
			s, err := v.loadVPS(gctx, sn)
			switch {
			case gone(err):
				return nil
			case err != nil && s != nil && !strings.HasPrefix(s.res.DisplayName, managedPrefix):
				// Not named the fleet's: an order's VPS is read again as
				// the order's.
				return nil
			}
			vs[i] = s
			return err
		})
	}
	if err := g.Wait(); err != nil {
		return nil, err
	}
	vs = slices.DeleteFunc(vs, func(s *vpsState) bool { return s == nil })
	bySN := map[string]*vpsState{}
	named := map[string]*vpsState{}
	for _, s := range vs {
		bySN[s.sn] = s
		if name, ok := strings.CutPrefix(s.res.DisplayName, managedPrefix); ok {
			named[name] = s
		}
	}
	os, err := v.orderings(ctx)
	if err != nil {
		return nil, err
	}
	claimed := map[int64]bool{}
	for _, o := range os {
		for _, id := range o.claims {
			claimed[id] = true
		}
	}

	var out []*listed
	taken := map[string]bool{}
	for _, name := range slices.Sorted(maps.Keys(os)) {
		o := os[name]
		checkedOut := o.rec.order != 0 || o.ordering != nil && o.ordering.ReadOnly
		if named[name] != nil || !checkedOut {
			continue
		}
		if err := v.keep(ctx, o); err != nil {
			return nil, fmt.Errorf("keeping %s's record: %w", name, err)
		}
		l, err := v.inFlight(ctx, name, o, bySN, claimed)
		if err != nil {
			return nil, err
		}
		if l == nil {
			continue
		}
		if l.vps != nil {
			taken[l.vps.sn] = true
		}
		out = append(out, l)
	}
	for _, s := range vs {
		if taken[s.sn] {
			continue
		}
		name, managed := strings.CutPrefix(s.res.DisplayName, managedPrefix)
		var o *ordering
		if managed {
			if o = os[name]; o != nil {
				if err := v.keep(ctx, o); err != nil {
					return nil, fmt.Errorf("keeping %s's record: %w", name, err)
				}
			}
		}
		n := v.vpsNode(s, o)
		if managed {
			n.ID, n.Name, n.Managed = name, name, true
			if o != nil && o.rec.order != 0 {
				at, err := v.placedAt(ctx, o.rec.order)
				if err != nil {
					return nil, err
				}
				if !at.IsZero() {
					n.CreatedAt = at
				}
			}
		}
		out = append(out, &listed{node: n, vps: s, ord: o})
	}
	return out, nil
}

// earliestExpiry is the soonest a VPS ordered at placed on term can expire:
// its months on, less a day for OVH's dates.
func earliestExpiry(placed time.Time, term string) time.Time {
	months := 1
	switch term {
	case upfront6:
		months = 6
	case upfront12:
		months = 12
	}
	return placed.AddDate(0, months, -1)
}

// inFlight is a checked-out order whose VPS isn't named yet; nil once it is
// done with.
func (v *VPS) inFlight(ctx context.Context, name string, o *ordering, bySN map[string]*vpsState, claimed map[int64]bool) (*listed, error) {
	r := o.rec
	n := &cloud.Node{
		Provider:  v.name,
		ID:        name,
		Name:      name,
		Location:  r.location,
		Plan:      r.plan,
		Term:      r.term,
		State:     cloud.StateProvisioning,
		Labels:    map[string]string{},
		Managed:   true,
		CreatedAt: o.created,
	}
	l := &listed{node: n, ord: o}
	cancelled := len(o.cancels) > 0
	// unseen is l while its VPS can't be seen.
	unseen := func() (*listed, error) {
		if cancelled {
			n.State = cloud.StateDeleting
		}
		return l, nil
	}
	if r.order == 0 {
		id, err := v.recoverOrder(ctx, o, claimed)
		if err != nil {
			return nil, err
		}
		if id == 0 {
			if v.now().Sub(o.created) > orderGrace {
				n.State = cloud.StateFailed
			}
			return unseen()
		}
		claimed[id] = true
		r.order = id
	}
	placed, err := v.placedAt(ctx, r.order)
	if err != nil {
		return nil, err
	}
	if !placed.IsZero() {
		n.CreatedAt = placed
	}
	var status string
	if err := v.call(ctx, "GET", "/me/order/"+strconv.FormatInt(r.order, 10)+"/status", nil, &status); err != nil {
		return nil, err
	}
	switch status {
	case "cancelled", "cancelling":
		if cancelled {
			return nil, v.dropCarts(ctx, o.carts())
		}
		n.State = cloud.StateFailed
		l.spent = true
		return l, nil
	case "delivered":
	default:
		return unseen()
	}
	sn, err := v.deliveredAs(ctx, r.order)
	if err != nil {
		return nil, err
	}
	if sn == "" {
		v.mu.Lock()
		since, ok := v.undetailed[r.order]
		if !ok {
			since = v.now()
			v.undetailed[r.order] = since
		}
		v.mu.Unlock()
		if v.now().Sub(since) > orderGrace {
			// Delivered, and its details name no VPS.
			n.State = cloud.StateFailed
		}
		return unseen()
	}
	v.mu.Lock()
	delete(v.undetailed, r.order)
	v.mu.Unlock()
	s := bySN[sn]
	if s == nil {
		s, err = v.loadVPS(ctx, sn)
		switch {
		case gone(err) && !placed.IsZero() && v.now().Before(earliestExpiry(placed, r.term)):
			// Delivered and not shown yet: it can't have expired.
			return unseen()
		case gone(err):
			// Gone at its expiry: its records are spent.
			return nil, v.dropCarts(ctx, o.carts())
		case err != nil:
			return nil, err
		}
	}
	l.vps = s
	deleting := s.info.Renew != nil && s.info.Renew.DeleteAtExpiration
	if cancelled && !deleting {
		err := v.cancel(ctx, s)
		if err != nil && ctx.Err() != nil {
			return nil, err
		}
		deleting = err == nil
	}
	v.mu.Lock()
	b, ok := v.boots[name]
	if cancelled {
		delete(v.boots, name)
	}
	v.mu.Unlock()
	vn := v.vpsNode(s, o)
	vn.ID, vn.Name, vn.Managed, vn.CreatedAt = name, name, true, n.CreatedAt
	l.node = vn
	switch {
	case deleting:
		vn.State = cloud.StateDeleting
		return l, nil
	case cancelled:
		// Its cancel failed: Delete tries it again.
		vn.State = cloud.StateProvisioning
		return l, nil
	}
	if ok {
		if err := v.boot(ctx, s, name, b); err != nil && ctx.Err() != nil {
			return nil, err
		}
		vn = v.vpsNode(s, o)
		vn.ID, vn.Name, vn.Managed, vn.CreatedAt = name, name, true, n.CreatedAt
		l.node = vn
	}
	if strings.HasPrefix(s.res.DisplayName, managedPrefix) {
		return l, nil
	}
	vn.State = cloud.StateProvisioning
	vn.Unbooted = !ok
	return l, nil
}

// vpsNode is a VPS's node; o is its order's carts, if any.
func (v *VPS) vpsNode(s *vpsState, o *ordering) *cloud.Node {
	n := &cloud.Node{
		Provider: v.name,
		ID:       s.sn,
		Name:     cmp.Or(s.res.DisplayName, s.sn),
		Location: datacenterOf(s.datacenter),
		Plan:     s.res.Model.Name,
		State:    vpsStateOf(s.res.State),
		Labels:   map[string]string{},
		Term:     monthly,
	}
	if o != nil {
		n.Location, n.Plan, n.Term = o.rec.location, o.rec.plan, o.rec.term
	}
	if t, ok := serviceDate(s.info.Creation); ok {
		n.CreatedAt = t
	}
	if t, ok := serviceDate(s.info.Expiration); ok {
		n.PaidThrough = t
	}
	for _, a := range s.ips {
		ip, err := netip.ParseAddr(a)
		if err != nil {
			continue
		}
		if ip.Is4() {
			n.IPv4 = append(n.IPv4, ip)
		} else {
			n.IPv6 = append(n.IPv6, ip)
		}
	}
	switch s.rebuild {
	case "", "done":
	case "error", "cancelled":
		n.State = cloud.StateFailed
	default:
		n.State = cloud.StateProvisioning
	}
	if s.info.Renew != nil && s.info.Renew.DeleteAtExpiration {
		n.State = cloud.StateDeleting
	}
	return n
}

// serviceDate parses a serviceInfos date, the start of its day in UTC.
func serviceDate(d string) (time.Time, bool) {
	if t, err := time.Parse(time.DateOnly, d); err == nil {
		return t, true
	}
	if t, err := time.Parse(time.RFC3339, d); err == nil {
		return t, true
	}
	return time.Time{}, false
}

func vpsStateOf(s string) cloud.State {
	switch s {
	case "running", "backuping":
		return cloud.StateRunning
	case "installing", "rebooting", "upgrading", "maintenance":
		return cloud.StateProvisioning
	case "stopped", "stopping", "rescued":
		return cloud.StateStopped
	}
	return cloud.StateUnknown
}

// osName is the OS a spec's image names.
func osName(image string) string {
	if image == "" || image == cloud.DefaultImage {
		return "Ubuntu 24.04"
	}
	return image
}

// postInstall is the script a rebuild runs on first boot: user data
// starting #! as is; other user data, and the SSH keys past the one the
// rebuild installs, seeded for cloud-init to run on a reboot.
func postInstall(userData []byte, keys []string) string {
	switch {
	case len(userData) == 0 && len(keys) <= 1:
		return ""
	case strings.HasPrefix(string(userData), "#!"):
		return string(userData)
	case len(userData) == 0:
		userData = []byte("#cloud-config\n")
	}
	meta := ""
	if len(keys) > 1 {
		// JSON is YAML.
		k, _ := json.Marshal(keys)
		meta = `echo '` + base64.StdEncoding.EncodeToString([]byte("public-keys: "+string(k)+"\n")) + `' | base64 -d >>"$seed/meta-data"
`
	}
	return `#!/bin/sh
set -eu
seed=/var/lib/cloud/seed/nocloud
mkdir -p "$seed"
echo '` + base64.StdEncoding.EncodeToString(userData) + `' | base64 -d >"$seed/user-data"
echo "instance-id: strims-$(date +%s)" >"$seed/meta-data"
` + meta + `echo 'datasource_list: [NoCloud, None]' >/etc/cloud/cloud.cfg.d/90-strims.cfg
cloud-init clean --logs --reboot
`
}

// boot rebuilds a delivered VPS from b and names it.
func (v *VPS) boot(ctx context.Context, s *vpsState, name string, b boot) error {
	path := "/vps/" + url.PathEscape(s.sn)
	v.mu.Lock()
	_, rebuilt := v.rebuilds[s.sn]
	v.mu.Unlock()
	if !rebuilt {
		image, err := v.image(ctx, s.sn, b.image)
		if err != nil {
			return err
		}
		req := map[string]any{"imageId": image}
		if b.key != "" {
			req["publicSshKey"] = b.key
			req["doNotSendPassword"] = true
		}
		if b.script != "" {
			req["postInstallScript"] = b.script
		}
		var task struct {
			ID int64 `json:"id"`
		}
		if err := v.call(ctx, "POST", path+"/rebuild", req, &task); err != nil {
			return err
		}
		v.mu.Lock()
		v.rebuilds[s.sn] = task.ID
		v.mu.Unlock()
		s.rebuild = "todo"
	}
	if err := v.call(ctx, "PUT", path, map[string]any{"displayName": managedPrefix + name}, nil); err != nil {
		return err
	}
	s.res.DisplayName = managedPrefix + name
	v.mu.Lock()
	delete(v.boots, name)
	v.mu.Unlock()
	return nil
}

// image is the ID of the image named name a VPS can be rebuilt with.
func (v *VPS) image(ctx context.Context, sn, name string) (string, error) {
	path := "/vps/" + url.PathEscape(sn) + "/images/available"
	var ids []string
	if err := v.call(ctx, "GET", path, nil, &ids); err != nil {
		return "", err
	}
	for _, id := range ids {
		var im struct {
			ID   string `json:"id"`
			Name string `json:"name"`
		}
		if err := v.call(ctx, "GET", path+"/"+url.PathEscape(id), nil, &im); err != nil {
			return "", err
		}
		if im.Name == name {
			return id, nil
		}
	}
	return "", fmt.Errorf("image %s for %s: %w", name, sn, cloud.ErrNotFound)
}

func (v *VPS) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	term := cmp.Or(spec.Term, monthly)
	switch {
	case term != monthly:
		return nil, fmt.Errorf("term %q: %w", spec.Term, cloud.ErrUnsupported)
	case len(spec.SSHKeys) > 1 && strings.HasPrefix(string(spec.UserData), "#!"):
		return nil, fmt.Errorf("%d ssh keys beside a script: %w", len(spec.SSHKeys), cloud.ErrUnsupported)
	case spec.NoIPv4:
		return nil, fmt.Errorf("ipv6-only: %w", cloud.ErrUnsupported)
	case spec.Firewall != "":
		return nil, fmt.Errorf("firewall: %w", cloud.ErrUnsupported)
	case spec.Name == "" || strings.ContainsAny(spec.Name, "/.") || len(managedPrefix+spec.Name) > maxDisplayName:
		return nil, fmt.Errorf("name %q: %w", spec.Name, cloud.ErrUnsupported)
	}
	b := boot{image: osName(spec.Image), script: postInstall(spec.UserData, spec.SSHKeys)}
	if len(spec.SSHKeys) > 0 {
		b.key = spec.SSHKeys[0]
	}
	ls, err := v.list(ctx)
	if err != nil {
		return nil, err
	}
	for _, l := range ls {
		if l.node.Name != spec.Name || !l.node.Managed {
			continue
		}
		if l.vps == nil && l.node.State == cloud.StateProvisioning {
			// Still ordered: its delivery boots it.
			v.mu.Lock()
			if _, ok := v.boots[spec.Name]; !ok {
				v.boots[spec.Name] = b
			}
			v.mu.Unlock()
		}
		if !l.node.Unbooted {
			return l.node, cloud.ErrExists
		}
		if err := v.boot(ctx, l.vps, spec.Name, b); err != nil {
			return l.node, err
		}
		n := v.vpsNode(l.vps, l.ord)
		n.ID, n.Name, n.Managed, n.CreatedAt = spec.Name, spec.Name, true, l.node.CreatedAt
		return n, cloud.ErrExists
	}
	p, err := v.prepare(ctx, spec, term, b.image)
	if err != nil {
		return nil, err
	}
	os, err := v.orderings(ctx)
	if err != nil {
		return nil, err
	}
	if o := os[spec.Name]; o != nil {
		// What an order that never reached checkout, or a node gone, left.
		stale := o.cancels
		if o.ordering != nil && !o.ordering.ReadOnly {
			stale = append(stale, *o.ordering)
		}
		if err := v.dropCarts(ctx, stale); err != nil {
			return nil, err
		}
	}
	r := p.rec
	order, err := v.order(ctx, p)
	if err != nil {
		return nil, err
	}
	v.mu.Lock()
	v.boots[spec.Name] = b
	v.mu.Unlock()
	r.order = order
	// Without its record, List finds the order from its cart.
	v.newCart(ctx, r.description())
	return &cloud.Node{
		Provider:  v.name,
		ID:        spec.Name,
		Name:      spec.Name,
		Location:  spec.Location,
		Plan:      spec.Plan,
		Term:      term,
		State:     cloud.StateProvisioning,
		Labels:    map[string]string{},
		Managed:   true,
		CreatedAt: v.now(),
	}, nil
}

// purchase is what a VPS is ordered with.
type purchase struct {
	rec     record
	os      string
	options []string
	// limit is the most its first payment may be: a period and its setup.
	limit cloud.Money
}

// prepare is spec's purchase on term, if its offer is sold and in stock.
func (v *VPS) prepare(ctx context.Context, spec cloud.NodeSpec, term, os string) (purchase, error) {
	m, err := v.loadMarket(ctx)
	if err != nil {
		return purchase{}, err
	}
	at := cloud.PlanAt{Plan: spec.Plan, Location: spec.Location}
	options, ok := m.options[spec.Plan][term]
	i := slices.IndexFunc(m.catalog.Offers, func(o cloud.Offer) bool { return o.Plan == at.Plan && o.Location == at.Location })
	if !ok || i < 0 {
		return purchase{}, fmt.Errorf("vps %s at %s: %w", spec.Plan, spec.Location, cloud.ErrNotFound)
	}
	j := slices.IndexFunc(m.catalog.Offers[i].Terms, func(t cloud.Term) bool { return t.Name == term })
	if j < 0 {
		return purchase{}, fmt.Errorf("vps %s on %s: %w", spec.Plan, term, cloud.ErrNotFound)
	}
	if !slices.Contains(m.os[spec.Plan], os) {
		return purchase{}, fmt.Errorf("os %s for %s: %w", os, spec.Plan, cloud.ErrNotFound)
	}
	stock, err := v.stock(ctx, m)
	if err != nil {
		return purchase{}, err
	}
	if !stock[at] {
		return purchase{}, fmt.Errorf("vps %s at %s: %w", spec.Plan, spec.Location, cloud.ErrSoldOut)
	}
	t := m.catalog.Offers[i].Terms[j]
	return purchase{
		rec:     record{name: spec.Name, plan: spec.Plan, location: spec.Location, term: term},
		os:      os,
		options: options,
		limit:   cloud.Money{Amount: t.Rate.Amount + t.Setup.Amount, Currency: t.Rate.Currency},
	}, nil
}

// order checks out p's cart, if its quote is within p's limit, and returns
// its order.
func (v *VPS) order(ctx context.Context, p purchase) (int64, error) {
	c, err := v.fill(ctx, p)
	if err != nil {
		return 0, err
	}
	path := "/order/cart/" + url.PathEscape(c.CartID)
	q, err := v.quote(ctx, c)
	if err == nil && (q.Currency != p.limit.Currency || q.Amount > p.limit.Amount+0.005) {
		// The catalog is stale: the next read fetches it.
		v.mu.Lock()
		v.market = nil
		v.mu.Unlock()
		err = fmt.Errorf("vps %s at %s: checkout quotes %.2f %s, past the offer's %.2f %s: %w",
			p.rec.plan, p.rec.location, q.Amount, q.Currency, p.limit.Amount, p.limit.Currency, cloud.ErrPriceChanged)
	}
	if err != nil {
		v.dropCarts(context.WithoutCancel(ctx), []cart{c})
		return 0, err
	}
	var o struct {
		OrderID int64 `json:"orderId"`
	}
	if err := v.call(ctx, "POST", path+"/checkout", map[string]any{
		"autoPayWithPreferredPaymentMethod": true, "waiveRetractationPeriod": true,
	}, &o); err != nil {
		return 0, err
	}
	return o.OrderID, nil
}

// quote is what checking out c would charge now, tax aside: its summary,
// which prices it as a checkout would.
func (v *VPS) quote(ctx context.Context, c cart) (cloud.Money, error) {
	var o struct {
		Prices struct {
			WithoutTax struct {
				CurrencyCode string  `json:"currencyCode"`
				Value        float64 `json:"value"`
			} `json:"withoutTax"`
		} `json:"prices"`
	}
	if err := v.call(ctx, "GET", "/order/cart/"+url.PathEscape(c.CartID)+"/summary", nil, &o); err != nil {
		return cloud.Money{}, err
	}
	return cloud.Money{Amount: o.Prices.WithoutTax.Value, Currency: o.Prices.WithoutTax.CurrencyCode}, nil
}

// fill makes p's cart: its VPS, configured, and its options. The cart goes
// if it can't be filled.
func (v *VPS) fill(ctx context.Context, p purchase) (_ cart, err error) {
	r := p.rec
	c, err := v.newCart(ctx, r.description())
	if err != nil {
		return c, err
	}
	defer func() {
		if err != nil {
			v.dropCarts(context.WithoutCancel(ctx), []cart{c})
		}
	}()
	path := "/order/cart/" + url.PathEscape(c.CartID)
	mode := modeOf(r.term)
	var defs []struct {
		PlanCode string `json:"planCode"`
		Prices   []struct {
			Capacities  []string `json:"capacities"`
			Duration    string   `json:"duration"`
			PricingMode string   `json:"pricingMode"`
		} `json:"prices"`
	}
	if err := v.call(ctx, "GET", path+"/vps", nil, &defs); err != nil {
		return c, err
	}
	duration := ""
	for _, d := range defs {
		for _, pr := range d.Prices {
			if d.PlanCode == r.plan && pr.PricingMode == mode && slices.Contains(pr.Capacities, "renew") {
				duration = pr.Duration
			}
		}
	}
	if duration == "" {
		return c, fmt.Errorf("vps %s on %s: %w", r.plan, r.term, cloud.ErrNotFound)
	}
	var item struct {
		ItemID int64 `json:"itemId"`
	}
	if err := v.call(ctx, "POST", path+"/vps", map[string]any{
		"planCode": r.plan, "duration": duration, "pricingMode": mode, "quantity": 1,
	}, &item); err != nil {
		return c, err
	}
	itemPath := path + "/item/" + strconv.FormatInt(item.ItemID, 10)
	set := map[string]string{"vps_datacenter": r.location, "vps_os": p.os}
	for _, label := range slices.Sorted(maps.Keys(set)) {
		if err := v.call(ctx, "POST", itemPath+"/configuration", map[string]any{"label": label, "value": set[label]}, nil); err != nil {
			return c, err
		}
	}
	var reqs []struct {
		Label    string `json:"label"`
		Required bool   `json:"required"`
	}
	if err := v.call(ctx, "GET", itemPath+"/requiredConfiguration", nil, &reqs); err != nil {
		return c, err
	}
	for _, q := range reqs {
		if _, ok := set[q.Label]; q.Required && !ok {
			return c, fmt.Errorf("vps %s needs %s: %w", r.plan, q.Label, cloud.ErrUnsupported)
		}
	}
	for _, o := range p.options {
		if err := v.call(ctx, "POST", path+"/vps/options", map[string]any{
			"itemId": item.ItemID, "planCode": o, "duration": duration, "pricingMode": mode, "quantity": 1,
		}, nil); err != nil {
			return c, err
		}
	}
	return c, nil
}

func (v *VPS) SetLabels(context.Context, string, map[string]string) (*cloud.Node, error) {
	return nil, fmt.Errorf("labels: %w", cloud.ErrUnsupported)
}

// Delete cancels a managed VPS at the end of its paid period; OVH removes
// it then. One not yet delivered is cancelled as List sees it delivered;
// the carts of an order OVH cancelled go.
func (v *VPS) Delete(ctx context.Context, id string) error {
	l, err := v.find(ctx, id)
	if err != nil {
		return err
	}
	switch {
	case !l.node.Managed:
		return fmt.Errorf("vps %s: %w", id, cloud.ErrUnmanaged)
	case l.spent:
		return v.dropCarts(ctx, l.ord.carts())
	case l.node.State == cloud.StateDeleting:
		return nil
	}
	v.mu.Lock()
	delete(v.boots, id)
	v.mu.Unlock()
	named := l.vps != nil && strings.HasPrefix(l.vps.res.DisplayName, managedPrefix)
	if !named && l.ord != nil && len(l.ord.cancels) == 0 {
		// Recorded, for whichever driver sees it delivered to cancel it.
		if _, err := v.newCart(ctx, cancelPrefix+id); err != nil {
			return err
		}
	}
	if l.vps == nil {
		return nil
	}
	return v.cancel(ctx, l.vps)
}

// cancel has OVH delete s at the end of its paid period.
func (v *VPS) cancel(ctx context.Context, s *vpsState) error {
	if s.info.Renew == nil {
		return fmt.Errorf("vps %s: no renewal to cancel", s.sn)
	}
	r := *s.info.Renew
	r.DeleteAtExpiration = true
	if err := v.call(ctx, "PUT", "/vps/"+url.PathEscape(s.sn)+"/serviceInfos", map[string]any{"renew": r}, nil); err != nil {
		return err
	}
	s.info.Renew = &r
	return nil
}
