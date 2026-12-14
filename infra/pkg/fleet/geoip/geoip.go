// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package geoip places viewers' address prefixes with DB-IP's IP to City
// Lite database (IP Geolocation by DB-IP, https://db-ip.com, CC BY 4.0),
// which it downloads each month into a directory and maps from there.
package geoip

import (
	"compress/gzip"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/oschwald/maxminddb-golang/v2"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// DBIPURL is DB-IP's URL of a month's database, %s its YYYY-MM.
const DBIPURL = "https://download.db-ip.com/free/dbip-city-lite-%s.mmdb.gz"

const (
	prefix = "dbip-city-lite-"
	suffix = ".mmdb"
)

// Options say where the database comes from and goes.
type Options struct {
	// Dir keeps the database: the newest month's, and nothing else.
	Dir string
	// Client fetches it; nil is http.DefaultClient.
	Client *http.Client
	// URL is a month's gzipped database, %s its YYYY-MM; empty is DBIPURL.
	URL string
	// Now is the clock; nil is time.Now.
	Now func() time.Time
}

// DB is the newest database Dir holds.
type DB struct {
	o     Options
	mu    sync.RWMutex
	r     *maxminddb.Reader
	month string
}

// errUnpublished is a month DB-IP has no database of yet.
var errUnpublished = errors.New("geoip: not published")

// Open maps this month's database, or last month's if this one's isn't
// out, downloading it into o.Dir if needed, and failing that the newest
// copy there. With none, it fails.
func Open(ctx context.Context, o Options) (*DB, error) {
	if o.Client == nil {
		o.Client = http.DefaultClient
	}
	if o.URL == "" {
		o.URL = DBIPURL
	}
	if o.Now == nil {
		o.Now = time.Now
	}
	if err := os.MkdirAll(o.Dir, 0o700); err != nil {
		return nil, fmt.Errorf("geoip: %w", err)
	}
	temps, _ := filepath.Glob(filepath.Join(o.Dir, "."+prefix+"*"))
	for _, t := range temps {
		os.Remove(t)
	}
	d := &DB{o: o}
	err := d.Refresh(ctx)
	if d.r == nil {
		if months := d.cached(); len(months) > 0 {
			err = d.use(months[len(months)-1])
		}
	}
	if d.r == nil {
		return nil, fmt.Errorf("geoip: no database: %w", err)
	}
	return d, nil
}

// Refresh moves to this month's database once it's out. Failing, it
// keeps the one it has.
func (d *DB) Refresh(ctx context.Context) error {
	now := d.o.Now().UTC()
	this := time.Date(now.Year(), now.Month(), 1, 0, 0, 0, 0, time.UTC)
	var errs []error
	for _, t := range []time.Time{this, this.AddDate(0, -1, 0)} {
		m := t.Format("2006-01")
		if d.current() >= m {
			break
		}
		if !slices.Contains(d.cached(), m) {
			if err := d.download(ctx, m); err != nil {
				if !errors.Is(err, errUnpublished) {
					errs = append(errs, err)
				}
				continue
			}
		}
		if err := d.use(m); err != nil {
			errs = append(errs, err)
			continue
		}
		break
	}
	if d.current() == "" && len(errs) == 0 {
		errs = append(errs, errUnpublished)
	}
	return errors.Join(errs...)
}

func (d *DB) current() string {
	d.mu.RLock()
	defer d.mu.RUnlock()
	return d.month
}

func (d *DB) path(month string) string { return filepath.Join(d.o.Dir, prefix+month+suffix) }

// cached are the months whose databases Dir holds, oldest first.
func (d *DB) cached() []string {
	paths, _ := filepath.Glob(filepath.Join(d.o.Dir, prefix+"*"+suffix))
	var months []string
	for _, p := range paths {
		m := strings.TrimSuffix(strings.TrimPrefix(filepath.Base(p), prefix), suffix)
		if _, err := time.Parse("2006-01", m); err == nil {
			months = append(months, m)
		}
	}
	slices.Sort(months)
	return months
}

// download unpacks month's database into Dir as it arrives.
func (d *DB) download(ctx context.Context, month string) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, fmt.Sprintf(d.o.URL, month), nil)
	if err != nil {
		return fmt.Errorf("geoip: %w", err)
	}
	res, err := d.o.Client.Do(req)
	if err != nil {
		return fmt.Errorf("geoip: downloading %s: %w", month, err)
	}
	defer res.Body.Close()
	switch {
	case res.StatusCode == http.StatusNotFound:
		return errUnpublished
	case res.StatusCode != http.StatusOK:
		return fmt.Errorf("geoip: downloading %s: %s", month, res.Status)
	}
	f, err := os.CreateTemp(d.o.Dir, "."+prefix+month+"-*")
	if err != nil {
		return fmt.Errorf("geoip: %w", err)
	}
	defer os.Remove(f.Name())
	z, err := gzip.NewReader(res.Body)
	if err == nil {
		_, err = io.Copy(f, z)
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err == nil {
		err = os.Rename(f.Name(), d.path(month))
	}
	if err != nil {
		return fmt.Errorf("geoip: downloading %s: %w", month, err)
	}
	return nil
}

// use maps month's database in place of the one in use, and removes
// older ones; one that fails to open is removed.
func (d *DB) use(month string) error {
	r, err := maxminddb.Open(d.path(month))
	if err != nil {
		os.Remove(d.path(month))
		return fmt.Errorf("geoip: %s: %w", month, err)
	}
	d.mu.Lock()
	old := d.r
	d.r, d.month = r, month
	d.mu.Unlock()
	if old != nil {
		old.Close()
	}
	for _, m := range d.cached() {
		if m < month {
			os.Remove(d.path(m))
		}
	}
	return nil
}

// Month is the database's month, YYYY-MM.
func (d *DB) Month() string { return d.current() }

// Close unmaps the database.
func (d *DB) Close() error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.r == nil {
		return nil
	}
	err := d.r.Close()
	d.r = nil
	return err
}

// Place is where the network of prefix is, an IPv4 /24 (3 bytes) or an
// IPv6 /48 (6 bytes), by its first address: false where the database has
// no location for it.
func (d *DB) Place(prefix []byte) (geo.Place, bool) {
	var a [16]byte
	var addr netip.Addr
	switch len(prefix) {
	case 3:
		copy(a[:], prefix)
		addr = netip.AddrFrom4([4]byte(a[:4]))
	case 6:
		copy(a[:], prefix)
		addr = netip.AddrFrom16(a)
	default:
		return geo.Place{}, false
	}
	var rec struct {
		Location struct {
			Latitude  *float64 `maxminddb:"latitude"`
			Longitude *float64 `maxminddb:"longitude"`
		} `maxminddb:"location"`
	}
	d.mu.RLock()
	defer d.mu.RUnlock()
	if d.r == nil {
		return geo.Place{}, false
	}
	res := d.r.Lookup(addr)
	if !res.Found() || res.Decode(&rec) != nil || rec.Location.Latitude == nil || rec.Location.Longitude == nil {
		return geo.Place{}, false
	}
	return geo.Locate(*rec.Location.Latitude, *rec.Location.Longitude), true
}
