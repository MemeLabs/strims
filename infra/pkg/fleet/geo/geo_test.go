// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package geo

import (
	"os"
	"regexp"
	"strconv"
	"strings"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud/snapshots"
)

const wan = "../../../../crates/strims-wan/src/"

func read(t *testing.T, name string) string {
	b, err := os.ReadFile(wan + name)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// block is the text of src from the first line containing start up to the
// next line equal to end.
func block(t *testing.T, src, start, end string) string {
	i := strings.Index(src, start)
	if i < 0 {
		t.Fatalf("no %q", start)
	}
	j := strings.Index(src[i:], "\n"+end+"\n")
	if j < 0 {
		t.Fatalf("no end of %q", start)
	}
	return src[i : i+j]
}

func num(t *testing.T, s string) float64 {
	f, err := strconv.ParseFloat(strings.ReplaceAll(s, "_", ""), 64)
	if err != nil {
		t.Fatal(err)
	}
	return f
}

// TestSameAsStrimsWan holds the tables equal to strims-wan's.
func TestSameAsStrimsWan(t *testing.T) {
	city := read(t, "city.rs")
	variant := map[string]City{}
	for i, m := range regexp.MustCompile(`City::(\w+) => "([a-z-]+)"`).FindAllStringSubmatch(city, -1) {
		if i >= len(Cities) || Cities[i].Name() != m[2] {
			t.Fatalf("city %d is %s in strims-wan", i, m[2])
		}
		variant[m[1]] = Cities[i]
	}
	if len(variant) != len(Cities) {
		t.Fatalf("strims-wan has %d cities, geo %d", len(variant), len(Cities))
	}
	var arms []string
	for _, line := range strings.Split(block(t, city, "pub const fn region", "    }"), "\n") {
		arms = append(arms, strings.TrimSpace(line))
	}
	regions := map[string]string{"NorthAmerica": "north-america", "SouthAmerica": "south-america", "Europe": "europe", "Africa": "africa", "Asia": "asia", "Oceania": "oceania"}
	var pending []City
	for _, tok := range regexp.MustCompile(`City::\w+|Region::\w+`).FindAllString(strings.Join(arms, " "), -1) {
		if r, ok := strings.CutPrefix(tok, "Region::"); ok {
			for _, c := range pending {
				if c.Region() != regions[r] {
					t.Errorf("%s is in %s in strims-wan", c, regions[r])
				}
			}
			pending = nil
			continue
		}
		pending = append(pending, variant[strings.TrimPrefix(tok, "City::")])
	}
	for _, m := range regexp.MustCompile(`City::(\w+) => \((-?[\d.]+), (-?[\d.]+)\)`).FindAllStringSubmatch(city, -1) {
		c := variant[m[1]]
		lat, lng := c.Coords()
		if lat != num(t, m[2]) || lng != num(t, m[3]) {
			t.Errorf("%s is at %s,%s in strims-wan", c, m[2], m[3])
		}
	}
	rows := regexp.MustCompile(`\[\s*([\d,\s]+)\],\s*// (\w+)`).FindAllStringSubmatch(block(t, city, "const RTT_MS", "];"), -1)
	if len(rows) != len(Cities) {
		t.Fatalf("strims-wan's RTT table has %d rows", len(rows))
	}
	for i, r := range rows {
		cols := strings.FieldsFunc(r[1], func(c rune) bool { return c == ',' || c == ' ' || c == '\n' })
		for j, col := range cols {
			if float64(rttMS[i][j]) != num(t, col) {
				t.Errorf("RTT %s-%s is %s ms in strims-wan", Cities[i], Cities[j], col)
			}
		}
	}

	access := read(t, "access.rs")
	kinds := map[string]Access{}
	for _, m := range regexp.MustCompile(`Access::(\w+) => "([a-z]+)"`).FindAllStringSubmatch(access, -1) {
		for _, a := range Accesses {
			if a.Name() == m[2] {
				kinds[m[1]] = a
			}
		}
	}
	if len(kinds) != len(Accesses) {
		t.Fatalf("strims-wan has accesses %v", kinds)
	}
	profiles := regexp.MustCompile(`Access::(\w+) => (?:bursty\(\s*)?p\(([\d_]+), ([\d_]+), ([\d_]+),`).FindAllStringSubmatch(access, -1)
	if len(profiles) != len(Accesses) {
		t.Fatalf("strims-wan has %d access profiles", len(profiles))
	}
	for _, m := range profiles {
		a := kinds[m[1]]
		if a.DownMbps() != num(t, m[2]) || a.UpMbps() != num(t, m[3]) || float64(a.LastMile().Microseconds()) != num(t, m[4]) {
			t.Errorf("%s is %s/%s Mbit/s, %s µs in strims-wan", a, m[2], m[3], m[4])
		}
	}
	residential := regexp.MustCompile(`\(Access::(\w+), (\d+)\)`).FindAllStringSubmatch(block(t, access, "pub const RESIDENTIAL", "];"), -1)
	if len(residential) != len(Residential) {
		t.Fatalf("strims-wan's residential mix has %d kinds", len(residential))
	}
	for i, m := range residential {
		if Residential[i].Value != kinds[m[1]] || float64(Residential[i].Weight) != num(t, m[2]) {
			t.Errorf("residential %d is %s %s in strims-wan", i, m[1], m[2])
		}
	}
	audience := regexp.MustCompile(`\(City::(\w+), (\d+)\)`).FindAllStringSubmatch(block(t, access, "pub const GLOBAL_AUDIENCE", "];"), -1)
	if len(audience) != len(GlobalAudience) {
		t.Fatalf("strims-wan's audience has %d cities", len(audience))
	}
	for i, m := range audience {
		if GlobalAudience[i].Value != variant[m[1]] || float64(GlobalAudience[i].Weight) != num(t, m[2]) {
			t.Errorf("audience %d is %s %s in strims-wan", i, m[1], m[2])
		}
	}
}

func TestPlaces(t *testing.T) {
	if p := Locate(50.48, 12.37); p.Hub != Frankfurt || p.SpurKm < 200 || p.SpurKm > 400 {
		t.Errorf("Falkenstein is at %+v", p)
	}
	if r := At(London).RTT(At(NewYork)); r != London.RTT(NewYork) {
		t.Errorf("London-New York %v", r)
	}
	fsn, ash := Locate(50.48, 12.37), Locate(39.05, -77.49)
	if fsn.RTT(ash) <= Frankfurt.RTT(NewYork) || fsn.RTT(ash) != ash.RTT(fsn) {
		t.Errorf("Falkenstein-Ashburn %v", fsn.RTT(ash))
	}

	s, err := snapshots.Latest()
	if err != nil {
		t.Fatal(err)
	}
	for _, a := range s.Accounts {
		for _, l := range a.Catalog.Locations {
			if p := Locate(l.Lat, l.Lng); p.SpurKm > 1500 {
				t.Logf("%s %s (%s) is %.0f km from %s", a.Name, l.ID, l.City, p.SpurKm, p.Hub)
			}
		}
	}
}
