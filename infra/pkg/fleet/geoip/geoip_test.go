// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package geoip

import (
	"bytes"
	"compress/gzip"
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/maxmind/mmdbwriter"
	"github.com/maxmind/mmdbwriter/mmdbtype"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// fixture is a database placing 203.0.113.0/24 in London, 2001:db8:1::/48
// in Tokyo, and 198.51.100.0/24 nowhere.
func fixture(t *testing.T) []byte {
	t.Helper()
	w, err := mmdbwriter.New(mmdbwriter.Options{DatabaseType: "DBIP-City-Lite", IPVersion: 6, RecordSize: 24, IncludeReservedNetworks: true})
	if err != nil {
		t.Fatal(err)
	}
	at := func(lat, lng float64) mmdbtype.Map {
		return mmdbtype.Map{"location": mmdbtype.Map{"latitude": mmdbtype.Float64(lat), "longitude": mmdbtype.Float64(lng)}}
	}
	for cidr, v := range map[string]mmdbtype.Map{
		"203.0.113.0/24":  at(51.51, -0.13),
		"2001:db8:1::/48": at(35.68, 139.69),
		"198.51.100.0/24": {"country": mmdbtype.Map{"iso_code": mmdbtype.String("ZZ")}},
	} {
		_, n, err := net.ParseCIDR(cidr)
		if err != nil {
			t.Fatal(err)
		}
		if err := w.Insert(n, v); err != nil {
			t.Fatal(err)
		}
	}
	var raw, z bytes.Buffer
	if _, err := w.WriteTo(&raw); err != nil {
		t.Fatal(err)
	}
	zw := gzip.NewWriter(&z)
	zw.Write(raw.Bytes())
	zw.Close()
	return z.Bytes()
}

// dbip serves months' databases, and fails while down.
type dbip struct {
	mu     sync.Mutex
	months map[string][]byte
	down   bool
	gets   []string
}

func (s *dbip) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.gets = append(s.gets, r.URL.Path)
	if s.down {
		http.Error(w, "down", http.StatusServiceUnavailable)
		return
	}
	m := strings.TrimSuffix(strings.TrimPrefix(r.URL.Path, "/dbip-city-lite-"), ".mmdb.gz")
	b, ok := s.months[m]
	if !ok {
		http.NotFound(w, r)
		return
	}
	w.Write(b)
}

func serve(t *testing.T, months ...string) (*dbip, Options) {
	t.Helper()
	db := fixture(t)
	s := &dbip{months: map[string][]byte{}}
	for _, m := range months {
		s.months[m] = db
	}
	srv := httptest.NewServer(s)
	t.Cleanup(srv.Close)
	now := time.Date(2027, 3, 10, 0, 0, 0, 0, time.UTC)
	return s, Options{Dir: t.TempDir(), Client: srv.Client(), URL: srv.URL + "/dbip-city-lite-%s.mmdb.gz", Now: func() time.Time { return now }}
}

func files(t *testing.T, dir string) []string {
	t.Helper()
	es, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, e := range es {
		names = append(names, e.Name())
	}
	return names
}

// TestPlaces places prefixes by their first address, from last month's
// database while this month's isn't out, and moves to this month's once
// it is, removing the old one.
func TestPlaces(t *testing.T) {
	s, o := serve(t, "2027-02")
	d, err := Open(context.Background(), o)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	if d.Month() != "2027-02" {
		t.Errorf("month %s", d.Month())
	}
	for _, tc := range []struct {
		prefix []byte
		hub    geo.City
		ok     bool
	}{
		{[]byte{203, 0, 113}, geo.London, true},
		{[]byte{0x20, 0x01, 0x0d, 0xb8, 0, 1}, geo.Tokyo, true},
		{[]byte{198, 51, 100}, 0, false},
		{[]byte{192, 0, 2}, 0, false},
		{[]byte{0x20, 0x01, 0x0d, 0xb8, 0, 2}, 0, false},
		{[]byte{203, 0, 113, 9}, 0, false},
		{nil, 0, false},
	} {
		p, ok := d.Place(tc.prefix)
		if ok != tc.ok || ok && p.Hub != tc.hub {
			t.Errorf("Place(%v) = %v, %v; want %v, %v", tc.prefix, p, ok, tc.hub, tc.ok)
		}
	}

	s.mu.Lock()
	s.months["2027-03"] = s.months["2027-02"]
	s.mu.Unlock()
	if err := d.Refresh(context.Background()); err != nil {
		t.Fatal(err)
	}
	if got := files(t, o.Dir); d.Month() != "2027-03" || len(got) != 1 || got[0] != "dbip-city-lite-2027-03.mmdb" {
		t.Errorf("month %s, files %v", d.Month(), got)
	}
	if _, ok := d.Place([]byte{203, 0, 113}); !ok {
		t.Error("no place after the move")
	}
	s.mu.Lock()
	s.gets = nil
	s.mu.Unlock()
	err = d.Refresh(context.Background())
	s.mu.Lock()
	defer s.mu.Unlock()
	if err != nil || len(s.gets) != 0 {
		t.Errorf("refreshing the current month: %v, fetched %v", err, s.gets)
	}
}

// TestCachedCopy keeps to the copy in Dir while DB-IP is down, and fails
// with none.
func TestCachedCopy(t *testing.T) {
	s, o := serve(t, "2027-01")
	o.Now = func() time.Time { return time.Date(2027, 2, 3, 0, 0, 0, 0, time.UTC) }
	d, err := Open(context.Background(), o)
	if err != nil {
		t.Fatal(err)
	}
	d.Close()
	s.mu.Lock()
	s.down = true
	s.mu.Unlock()
	o.Now = func() time.Time { return time.Date(2027, 4, 3, 0, 0, 0, 0, time.UTC) }
	d, err = Open(context.Background(), o)
	if err != nil {
		t.Fatal(err)
	}
	if d.Month() != "2027-01" {
		t.Errorf("month %s", d.Month())
	}
	if err := d.Refresh(context.Background()); err == nil {
		t.Error("a refresh while DB-IP is down succeeded")
	}
	if _, ok := d.Place([]byte{203, 0, 113}); !ok || d.Month() != "2027-01" {
		t.Errorf("lost the copy in use: month %q", d.Month())
	}
	d.Close()

	o.Dir = t.TempDir()
	if _, err := Open(context.Background(), o); err == nil {
		t.Error("opened with no database")
	}
	if got := files(t, o.Dir); len(got) != 0 {
		t.Errorf("left %v", got)
	}
}

// TestDBIP places well-known networks with the real database: set
// GEOIP_DBIP to an unpacked dbip-city-lite .mmdb.
func TestDBIP(t *testing.T) {
	path := os.Getenv("GEOIP_DBIP")
	if path == "" {
		t.Skip("GEOIP_DBIP names no database")
	}
	dir := t.TempDir()
	if err := os.Symlink(path, filepath.Join(dir, "dbip-city-lite-2000-01.mmdb")); err != nil {
		t.Fatal(err)
	}
	d := &DB{o: Options{Dir: dir}}
	if err := d.use("2000-01"); err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	for _, tc := range []struct {
		name   string
		prefix []byte
		hub    geo.City
	}{
		{"RIPE NCC", []byte{193, 0, 6}, geo.Amsterdam},
		{"RIPE NCC v6", []byte{0x20, 0x01, 0x06, 0x7c, 0x02, 0xe8}, geo.Amsterdam},
	} {
		p, ok := d.Place(tc.prefix)
		t.Logf("%s: %v %v", tc.name, p, ok)
		if !ok || p.Hub != tc.hub {
			t.Errorf("%s: %v, %v; want %v", tc.name, p, ok, tc.hub)
		}
	}
}
