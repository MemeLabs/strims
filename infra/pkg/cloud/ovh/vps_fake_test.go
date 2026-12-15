// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package ovh

import (
	"encoding/json"
	"fmt"
	"maps"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"
)

// fakeVPSAPI is OVH's VPS, cart and order API in memory, for account
// subsidiary US. Only assigned carts list, an update's expiry must have a
// numeric offset, and the order list ignores date.from. An order moves on
// each time its status is read: checking, delivering, then delivered with
// its VPS; a rebuild task on each read: todo, doing, done.
type fakeVPSAPI struct {
	t  *testing.T
	mu sync.Mutex
	// stock is the Linux stock by plan and datacenter.
	stock map[[2]string]string
	// failRecords fails this many creates of a cart with an order ID.
	failRecords int
	// cancel cancels orders instead of delivering them.
	cancel bool
	// quote is what a checkout costs, tax aside.
	quote float64
	// catalogs counts the catalog's reads.
	catalogs int
	// lag hides the VPSes delivered until shown.
	lag bool
	// hidden VPSes aren't found; expired ones answer 460 past their first
	// read, and failing ones 500.
	hidden, expired, failing map[string]bool
	// failRenames fails this many renames.
	failRenames int
	// undetailed orders' details never name their VPS.
	undetailed bool

	next   int64
	carts  map[string]*fakeCart
	orders map[int64]*fakeOrder
	vpses  map[string]*fakeVPS
	tasks  map[int64]*fakeTask
	// Rebuilds are the rebuild requests, by serviceName.
	Rebuilds map[string][]map[string]any
	// Renews are the renew PUTs, by serviceName.
	Renews map[string][]renew
}

type fakeCart struct {
	ID          string
	Description string
	Expire      time.Time
	ReadOnly    bool
	Assigned    bool
	Plan        string
	Config      map[string]string
	Options     []string
	Mode        string
}

type fakeOrder struct {
	ID       int64
	Date     time.Time
	Status   string
	Plan, DC string
	VPS      string
}

type fakeVPS struct {
	Name, DisplayName, State, Model, DC string
	Info                                serviceInfos
	IPs                                 []string
}

type fakeTask struct {
	VPS   string
	State string
}

func newFakeVPSAPI(t *testing.T) *fakeVPSAPI {
	return &fakeVPSAPI{
		t:        t,
		stock:    map[[2]string]string{{"vps-2027-model1", "US-EAST-VA"}: "available", {"vps-2027-model1", "US-WEST-OR"}: "out-of-stock"},
		next:     100,
		quote:    5.35,
		carts:    map[string]*fakeCart{},
		orders:   map[int64]*fakeOrder{},
		vpses:    map[string]*fakeVPS{},
		tasks:    map[int64]*fakeTask{},
		hidden:   map[string]bool{},
		expired:  map[string]bool{},
		failing:  map[string]bool{},
		Rebuilds: map[string][]map[string]any{},
		Renews:   map[string][]renew{},
	}
}

// provider is an ovh-vps account served by f.
func (f *fakeVPSAPI) provider() *VPS {
	v, err := NewVPS("vps", VPSConfig{Endpoint: "ovh-us", ClientID: "id", ClientSecret: "secret"}, &http.Client{Transport: f})
	if err != nil {
		f.t.Fatal(err)
	}
	v.now = func() time.Time { return now }
	return v
}

func (f *fakeVPSAPI) RoundTrip(r *http.Request) (*http.Response, error) {
	rec := httptest.NewRecorder()
	f.mux().ServeHTTP(rec, r)
	return rec.Result(), nil
}

func (f *fakeVPSAPI) id() int64 {
	f.next++
	return f.next
}

func reply(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(v)
}

func notFound(w http.ResponseWriter) {
	w.WriteHeader(http.StatusNotFound)
	reply(w, map[string]string{"class": "Client::NotFound", "message": "not found"})
}

func decode(w http.ResponseWriter, r *http.Request, v any) bool {
	if err := json.NewDecoder(r.Body).Decode(v); err != nil {
		w.WriteHeader(http.StatusBadRequest)
		reply(w, map[string]string{"class": "Client::BadRequest", "message": err.Error()})
		return false
	}
	return true
}

func (f *fakeVPSAPI) mux() *http.ServeMux {
	m := http.NewServeMux()
	h := func(pattern string, fn func(w http.ResponseWriter, r *http.Request)) {
		m.HandleFunc(pattern, func(w http.ResponseWriter, r *http.Request) {
			f.mu.Lock()
			defer f.mu.Unlock()
			fn(w, r)
		})
	}
	h("POST /oauth2/token", func(w http.ResponseWriter, r *http.Request) {
		reply(w, map[string]any{"access_token": "token", "token_type": "bearer", "expires_in": 3600})
	})
	h("GET /1.0/order/catalog/public/vps", func(w http.ResponseWriter, r *http.Request) {
		f.catalogs++
		w.Write(fakeVPSCatalog)
	})
	h("GET /1.0/vps/order/rule/datacenter/aggregated", func(w http.ResponseWriter, r *http.Request) {
		type dc struct {
			Datacenter    string `json:"datacenter"`
			LinuxStatus   string `json:"linuxStatus"`
			RemoteStorage bool   `json:"remoteStorage"`
		}
		type model struct {
			PlanCode    string `json:"planCode"`
			Datacenters []dc   `json:"datacenters"`
		}
		var out struct {
			Models []model `json:"models"`
		}
		for _, code := range strings.Split(r.URL.Query().Get("planCodes"), ",") {
			md := model{PlanCode: code}
			for _, k := range slices.SortedFunc(maps.Keys(f.stock), func(a, b [2]string) int { return strings.Compare(a[1], b[1]) }) {
				if k[0] == code {
					// Remote storage, never ordered, is always in stock.
					md.Datacenters = append(md.Datacenters, dc{k[1], f.stock[k], false}, dc{k[1], "available", true})
				}
			}
			out.Models = append(out.Models, md)
		}
		reply(w, out)
	})

	h("GET /1.0/order/cart", func(w http.ResponseWriter, r *http.Request) {
		ids := []string{}
		for id, c := range f.carts {
			if c.Assigned {
				ids = append(ids, id)
			}
		}
		slices.Sort(ids)
		reply(w, ids)
	})
	h("POST /1.0/order/cart", func(w http.ResponseWriter, r *http.Request) {
		var in struct {
			OvhSubsidiary string    `json:"ovhSubsidiary"`
			Description   string    `json:"description"`
			Expire        time.Time `json:"expire"`
		}
		if !decode(w, r, &in) {
			return
		}
		if in.OvhSubsidiary != "US" {
			f.t.Errorf("cart for subsidiary %q", in.OvhSubsidiary)
		}
		if rec, ok := parseRecord(in.Description); ok && rec.order != 0 && f.failRecords > 0 {
			f.failRecords--
			w.WriteHeader(http.StatusInternalServerError)
			reply(w, map[string]string{"class": "Server::InternalServerError", "message": "boom"})
			return
		}
		c := &fakeCart{ID: fmt.Sprintf("cart-%d", f.id()), Description: in.Description, Expire: in.Expire, Config: map[string]string{}}
		f.carts[c.ID] = c
		reply(w, c.json())
	})
	h("GET /1.0/order/cart/{cart}", func(w http.ResponseWriter, r *http.Request) {
		if c := f.carts[r.PathValue("cart")]; c != nil {
			reply(w, c.json())
			return
		}
		notFound(w)
	})
	h("PUT /1.0/order/cart/{cart}", func(w http.ResponseWriter, r *http.Request) {
		c := f.carts[r.PathValue("cart")]
		var in struct {
			Expire string `json:"expire"`
		}
		if c == nil || !decode(w, r, &in) {
			notFound(w)
			return
		}
		t, err := time.Parse(cartTime, in.Expire)
		if err != nil || strings.HasSuffix(in.Expire, "Z") {
			w.WriteHeader(http.StatusBadRequest)
			reply(w, map[string]string{"class": "Client::BadRequest", "message": "Parameter expire isn't formatted correctly"})
			return
		}
		c.Expire = t
		reply(w, c.json())
	})
	h("DELETE /1.0/order/cart/{cart}", func(w http.ResponseWriter, r *http.Request) {
		delete(f.carts, r.PathValue("cart"))
	})
	h("POST /1.0/order/cart/{cart}/assign", func(w http.ResponseWriter, r *http.Request) {
		if c := f.carts[r.PathValue("cart")]; c != nil {
			c.Assigned = true
			return
		}
		notFound(w)
	})
	h("GET /1.0/order/cart/{cart}/vps", func(w http.ResponseWriter, r *http.Request) {
		type price struct {
			Capacities  []string `json:"capacities"`
			Duration    string   `json:"duration"`
			PricingMode string   `json:"pricingMode"`
		}
		var out []map[string]any
		for _, code := range []string{"vps-2027-model1", "vps-2027-model2"} {
			out = append(out, map[string]any{"planCode": code, "prices": []price{
				{[]string{"installation", "renew"}, "P1M", "default"},
				{[]string{"installation", "renew"}, "P1M", "upfront6"},
				{[]string{"installation", "renew"}, "P1M", "upfront12"},
			}})
		}
		reply(w, out)
	})
	h("POST /1.0/order/cart/{cart}/vps", func(w http.ResponseWriter, r *http.Request) {
		c := f.carts[r.PathValue("cart")]
		var in struct {
			PlanCode, Duration, PricingMode string
			Quantity                        int
		}
		if c == nil || !decode(w, r, &in) {
			return
		}
		if in.Duration != "P1M" || in.PricingMode != "default" || in.Quantity != 1 {
			f.t.Errorf("cart item %+v", in)
		}
		c.Plan, c.Mode = in.PlanCode, in.PricingMode
		reply(w, map[string]any{"itemId": 7})
	})
	h("POST /1.0/order/cart/{cart}/item/7/configuration", func(w http.ResponseWriter, r *http.Request) {
		var in struct{ Label, Value string }
		if !decode(w, r, &in) {
			return
		}
		f.carts[r.PathValue("cart")].Config[in.Label] = in.Value
		reply(w, map[string]any{"id": 1, "label": in.Label, "value": in.Value})
	})
	h("GET /1.0/order/cart/{cart}/item/7/requiredConfiguration", func(w http.ResponseWriter, r *http.Request) {
		reply(w, []map[string]any{{"label": "vps_datacenter", "required": true}, {"label": "vps_os", "required": false}})
	})
	h("POST /1.0/order/cart/{cart}/vps/options", func(w http.ResponseWriter, r *http.Request) {
		var in struct {
			ItemID   int64
			PlanCode string
		}
		if !decode(w, r, &in) {
			return
		}
		c := f.carts[r.PathValue("cart")]
		c.Options = append(c.Options, in.PlanCode)
		reply(w, map[string]any{"itemId": 8})
	})
	h("GET /1.0/order/cart/{cart}/summary", func(w http.ResponseWriter, r *http.Request) {
		if f.carts[r.PathValue("cart")] == nil {
			notFound(w)
			return
		}
		price := func(v float64) map[string]any { return map[string]any{"currencyCode": "USD", "value": v} }
		reply(w, map[string]any{"orderId": nil, "prices": map[string]any{"withoutTax": price(f.quote), "withTax": price(f.quote * 1.1)}})
	})
	h("POST /1.0/order/cart/{cart}/checkout", func(w http.ResponseWriter, r *http.Request) {
		c := f.carts[r.PathValue("cart")]
		var in struct {
			AutoPayWithPreferredPaymentMethod, WaiveRetractationPeriod bool
		}
		if c == nil || !decode(w, r, &in) {
			return
		}
		if !in.AutoPayWithPreferredPaymentMethod || !in.WaiveRetractationPeriod {
			f.t.Errorf("checkout %+v", in)
		}
		c.ReadOnly = true
		o := &fakeOrder{ID: f.id(), Date: now, Status: "checking", Plan: c.Plan, DC: c.Config["vps_datacenter"]}
		f.orders[o.ID] = o
		reply(w, map[string]any{"orderId": o.ID})
	})

	h("GET /1.0/me/order", func(w http.ResponseWriter, r *http.Request) {
		if _, err := time.Parse(time.RFC3339, r.URL.Query().Get("date.from")); err != nil {
			f.t.Errorf("orders from %q", r.URL.Query().Get("date.from"))
		}
		reply(w, slices.Sorted(maps.Keys(f.orders)))
	})
	h("GET /1.0/me/order/{order}", func(w http.ResponseWriter, r *http.Request) {
		o := f.order(r)
		if o == nil {
			notFound(w)
			return
		}
		reply(w, map[string]any{"orderId": o.ID, "date": o.Date.Format(cartTime)})
	})
	h("GET /1.0/me/order/{order}/status", func(w http.ResponseWriter, r *http.Request) {
		o := f.order(r)
		if o == nil {
			notFound(w)
			return
		}
		reply(w, o.Status)
		f.advance(o)
	})
	h("GET /1.0/me/order/{order}/details", func(w http.ResponseWriter, r *http.Request) {
		reply(w, []int64{1, 2})
	})
	h("GET /1.0/me/order/{order}/details/{detail}", func(w http.ResponseWriter, r *http.Request) {
		o := f.order(r)
		domain := "*001"
		if r.PathValue("detail") == "1" && o.VPS != "" && !f.undetailed {
			domain = o.VPS
		}
		reply(w, map[string]any{"domain": domain})
	})
	h("GET /1.0/me/order/{order}/details/{detail}/extension", func(w http.ResponseWriter, r *http.Request) {
		o := f.order(r)
		code := o.Plan
		if r.PathValue("detail") == "2" {
			code = "option-linux"
		}
		reply(w, map[string]any{"order": map[string]any{
			"plan":           map[string]any{"code": code},
			"configurations": []map[string]string{{"label": "vps_datacenter", "value": o.DC}},
		}})
	})

	h("GET /1.0/vps", func(w http.ResponseWriter, r *http.Request) {
		sns := []string{}
		for sn := range f.vpses {
			if !f.hidden[sn] {
				sns = append(sns, sn)
			}
		}
		slices.Sort(sns)
		reply(w, sns)
	})
	vps := func(fn func(w http.ResponseWriter, r *http.Request, s *fakeVPS)) func(w http.ResponseWriter, r *http.Request) {
		return func(w http.ResponseWriter, r *http.Request) {
			sn := r.PathValue("vps")
			s := f.vpses[sn]
			sub := r.URL.Path != "/1.0/vps/"+sn
			switch {
			case s == nil || f.hidden[sn]:
				notFound(w)
			case sub && f.expired[sn]:
				w.WriteHeader(statusExpired)
				reply(w, map[string]string{"class": "Client::ServiceExpired", "message": "This service is expired"})
			case sub && f.failing[sn]:
				w.WriteHeader(http.StatusInternalServerError)
				reply(w, map[string]string{"class": "Server::InternalServerError", "message": "boom"})
			default:
				fn(w, r, s)
			}
		}
	}
	h("GET /1.0/vps/{vps}", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		reply(w, map[string]any{"name": s.Name, "displayName": s.DisplayName, "state": s.State, "model": map[string]string{"name": s.Model}})
	}))
	h("PUT /1.0/vps/{vps}", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		var in struct{ DisplayName string }
		if !decode(w, r, &in) {
			return
		}
		if f.failRenames > 0 {
			f.failRenames--
			w.WriteHeader(http.StatusInternalServerError)
			reply(w, map[string]string{"class": "Server::InternalServerError", "message": "boom"})
			return
		}
		s.DisplayName = in.DisplayName
	}))
	h("GET /1.0/vps/{vps}/serviceInfos", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		reply(w, s.Info)
	}))
	h("PUT /1.0/vps/{vps}/serviceInfos", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		var in struct{ Renew renew }
		if decode(w, r, &in) {
			s.Info.Renew = &in.Renew
			f.Renews[s.Name] = append(f.Renews[s.Name], in.Renew)
		}
	}))
	h("GET /1.0/vps/{vps}/ips", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		reply(w, s.IPs)
	}))
	h("GET /1.0/vps/{vps}/datacenter", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		reply(w, map[string]string{"name": s.DC})
	}))
	h("GET /1.0/vps/{vps}/images/available", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		reply(w, []string{"img-debian", "img-ubuntu"})
	}))
	h("GET /1.0/vps/{vps}/images/available/{image}", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		names := map[string]string{"img-debian": "Debian 13", "img-ubuntu": "Ubuntu 24.04"}
		reply(w, map[string]string{"id": r.PathValue("image"), "name": names[r.PathValue("image")]})
	}))
	h("POST /1.0/vps/{vps}/rebuild", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		var in map[string]any
		if !decode(w, r, &in) {
			return
		}
		f.Rebuilds[s.Name] = append(f.Rebuilds[s.Name], in)
		id := f.id()
		f.tasks[id] = &fakeTask{VPS: s.Name, State: "todo"}
		s.State = "installing"
		reply(w, map[string]any{"id": id, "state": "todo"})
	}))
	h("GET /1.0/vps/{vps}/tasks/{task}", vps(func(w http.ResponseWriter, r *http.Request, s *fakeVPS) {
		id, _ := strconv.ParseInt(r.PathValue("task"), 10, 64)
		tk := f.tasks[id]
		if tk == nil || tk.VPS != s.Name {
			notFound(w)
			return
		}
		reply(w, map[string]any{"id": id, "state": tk.State})
		switch tk.State {
		case "todo":
			tk.State = "doing"
		case "doing":
			tk.State = "done"
			s.State = "running"
		}
	}))
	return m
}

func (c *fakeCart) json() map[string]any {
	return map[string]any{"cartId": c.ID, "description": c.Description, "expire": c.Expire, "readOnly": c.ReadOnly, "items": []int64{}}
}

func (f *fakeVPSAPI) order(r *http.Request) *fakeOrder {
	id, _ := strconv.ParseInt(r.PathValue("order"), 10, 64)
	return f.orders[id]
}

// advance moves an order on after its status is read.
func (f *fakeVPSAPI) advance(o *fakeOrder) {
	switch {
	case o.Status == "checking" && f.cancel:
		o.Status = "cancelled"
	case o.Status == "checking":
		o.Status = "delivering"
	case o.Status == "delivering":
		f.deliver(o)
	}
}

func (f *fakeVPSAPI) deliver(o *fakeOrder) {
	o.Status = "delivered"
	o.VPS = fmt.Sprintf("vps-%d.vps.ovh.us", o.ID)
	f.hidden[o.VPS] = f.lag
	period := int64(1)
	f.vpses[o.VPS] = &fakeVPS{
		Name: o.VPS, State: "running", Model: "vps-2027-model1", DC: "us-east-vin",
		IPs: []string{"203.0.113.9", "2001:db8::9"},
		Info: serviceInfos{
			Creation: now.Format(time.DateOnly), Expiration: now.AddDate(0, 1, 0).Format(time.DateOnly),
			Renew: &renew{Automatic: true, Period: &period},
		},
	}
}

// fakeVPSCatalog sells vps-2027-model1 at two US datacenters, a Local Zone
// plan, and model2 at an APAC datacenter only.
var fakeVPSCatalog = []byte(`{
"locale": {"currencyCode": "USD", "subsidiary": "US"},
"plans": [
 {"planCode": "vps-2027-model1", "product": "vps-2027-model1",
  "pricings": [
   {"capacities": ["installation"], "mode": "default", "price": 0, "repeat": {"min": 1}},
   {"capacities": ["renew"], "mode": "default", "price": 535000000, "repeat": {"min": 1}},
   {"capacities": ["renew"], "mode": "upfront12", "price": 454000000, "repeat": {"min": 12}},
   {"capacities": ["renew"], "mode": "upfront6", "price": 508000000, "repeat": {"min": 6}},
   {"capacities": ["renew"], "mode": "degressivity12", "price": 400000000, "repeat": {"min": 1}}],
  "configurations": [
   {"name": "region", "values": ["united_states"]},
   {"name": "vps_datacenter", "values": ["US-EAST-VA", "US-WEST-OR"]},
   {"name": "vps_os", "values": ["Debian 13", "Ubuntu 24.04"]}],
  "addonFamilies": [
   {"name": "os", "mandatory": true, "addons": ["option-windows", "option-linux"]},
   {"name": "automatedBackup", "mandatory": true, "addons": ["option-backup-7", "option-backup-1"]},
   {"name": "storage", "mandatory": true, "addons": ["option-storage-remote", "option-storage-local"]},
   {"name": "snapshot", "mandatory": false, "addons": ["option-snapshot"]}]},
 {"planCode": "vps-2027-model1.LZ", "product": "vps-2027-model1",
  "pricings": [{"capacities": ["renew"], "mode": "default", "price": 600000000, "repeat": {"min": 1}}],
  "configurations": [{"name": "vps_datacenter", "values": ["US-EAST-VA"]}], "addonFamilies": []},
 {"planCode": "vps-2027-model2-ca", "product": "vps-2027-model2",
  "pricings": [{"capacities": ["renew"], "mode": "default", "price": 1000000000, "repeat": {"min": 1}}],
  "configurations": [{"name": "vps_datacenter", "values": ["SGP", "SYD"]}], "addonFamilies": []}],
"products": [
 {"name": "vps-2027-model1", "blobs": {"technical": {"cpu": {"cores": 2}, "memory": {"size": 4}, "storage": {"disks": [{"capacity": 40}]}, "bandwidth": {"level": 500, "unlimited": true}}}},
 {"name": "vps-2027-model2", "blobs": {"technical": {"cpu": {"cores": 4}, "memory": {"size": 8}, "storage": {"disks": [{"capacity": 75}]}, "bandwidth": {"level": 1000, "unlimited": true}}}}],
"addons": [
 {"planCode": "option-linux", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 0},
  {"capacities": ["renew"], "mode": "upfront6", "price": 0},
  {"capacities": ["renew"], "mode": "upfront12", "price": 0}]},
 {"planCode": "option-windows", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 900000000},
  {"capacities": ["renew"], "mode": "upfront6", "price": 900000000},
  {"capacities": ["renew"], "mode": "upfront12", "price": 900000000}]},
 {"planCode": "option-backup-1", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 50000000, "promotions": [{"duration": null, "endDate": null, "discount": {"value": 50000000}}]},
  {"capacities": ["renew"], "mode": "upfront6", "price": 50000000, "promotions": [{"duration": null, "endDate": null, "discount": {"value": 50000000}}]},
  {"capacities": ["renew"], "mode": "upfront12", "price": 50000000, "promotions": [{"duration": 3, "endDate": "2026-12-01T00:00:00Z", "discount": {"value": 50000000}}]}]},
 {"planCode": "option-storage-remote", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 0},
  {"capacities": ["renew"], "mode": "upfront6", "price": 0},
  {"capacities": ["renew"], "mode": "upfront12", "price": 0}]},
 {"planCode": "option-storage-local", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 0},
  {"capacities": ["renew"], "mode": "upfront6", "price": 0},
  {"capacities": ["renew"], "mode": "upfront12", "price": 0}]},
 {"planCode": "option-backup-7", "pricings": [
  {"capacities": ["renew"], "mode": "default", "price": 140000000},
  {"capacities": ["renew"], "mode": "upfront6", "price": 140000000},
  {"capacities": ["renew"], "mode": "upfront12", "price": 140000000}]}]
}`)
