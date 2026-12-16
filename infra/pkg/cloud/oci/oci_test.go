// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package oci

import (
	"crypto"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/pem"
	"math"
	"net/http"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

// replayConfig is the account recordings are scrubbed to; replayAD
// stands in for the tenancy's availability domain prefix.
var replayConfig = Config{
	Common:      cloud.Common{Driver: "oci"},
	Tenancy:     "ocid1.tenancy.oc1..tenancy",
	User:        "ocid1.user.oc1..user",
	Fingerprint: "00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00",
	Region:      "us-ashburn-1",
	Compartment: "ocid1.compartment.oc1..compartment",
}

const replayAD = "Abcd"

// testKey is a fresh API key's PEM.
func testKey(t testing.TB) string {
	k, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	b, err := x509.MarshalPKCS8PrivateKey(k)
	if err != nil {
		t.Fatal(err)
	}
	return string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: b}))
}

// TestSigningString signs Oracle's example GET as its request signatures
// page has it.
func TestSigningString(t *testing.T) {
	u := "https://iaas.us-phoenix-1.oraclecloud.com/20160918/instances?" + query(
		"availabilityDomain", "Pjwf: PHX-AD-1",
		"compartmentId", "ocid1.compartment.oc1..aaaaaaaam3we6vgnherjq5q2idnccdflvjsnog7mlr6rtdb25gilchfeyjxa",
		"displayName", "TeamXInstances",
		"volumeId", "ocid1.volume.oc1.phx.abyhqljrgvttnlx73nmrwfaux7kcvzfs3s66izvxf2h4lgvyndsdsnoiwr5q",
	)
	r, err := http.NewRequest(http.MethodGet, u, nil)
	if err != nil {
		t.Fatal(err)
	}
	want := "date: Thu, 05 Jan 2014 21:31:40 GMT\n" +
		"(request-target): get /20160918/instances?availabilityDomain=Pjwf%3A%20PHX-AD-1&compartmentId=ocid1.compartment.oc1..aaaaaaaam3we6vgnherjq5q2idnccdflvjsnog7mlr6rtdb25gilchfeyjxa&displayName=TeamXInstances&volumeId=ocid1.volume.oc1.phx.abyhqljrgvttnlx73nmrwfaux7kcvzfs3s66izvxf2h4lgvyndsdsnoiwr5q\n" +
		"host: iaas.us-phoenix-1.oraclecloud.com"
	if got := signingString(r.Method, r.URL, "Thu, 05 Jan 2014 21:31:40 GMT"); got != want {
		t.Errorf("signing string\n%s\nwant\n%s", got, want)
	}

	c := replayConfig
	c.PrivateKey = testKey(t)
	p, err := New("oci", c, nil)
	if err != nil {
		t.Fatal(err)
	}
	// The example's date was a Sunday.
	date := "Thu, 02 Jan 2014 21:31:40 GMT"
	p.now = func() time.Time { return time.Date(2014, 1, 2, 21, 31, 40, 0, time.UTC) }
	if err := p.sign(r); err != nil {
		t.Fatal(err)
	}
	if got := r.Header.Get("Date"); got != date {
		t.Errorf("Date %q, want %q", got, date)
	}
	m := regexp.MustCompile(`^Signature version="1",keyId="([^"]+)",algorithm="rsa-sha256",headers="date \(request-target\) host",signature="([^"]+)"$`).
		FindStringSubmatch(r.Header.Get("Authorization"))
	if m == nil {
		t.Fatalf("Authorization %q", r.Header.Get("Authorization"))
	}
	if m[1] != c.Tenancy+"/"+c.User+"/"+c.Fingerprint {
		t.Errorf("keyId %q", m[1])
	}
	sig, err := base64.StdEncoding.DecodeString(m[2])
	if err != nil {
		t.Fatal(err)
	}
	h := sha256.Sum256([]byte(signingString(r.Method, r.URL, date)))
	if err := rsa.VerifyPKCS1v15(&p.key.PublicKey, crypto.SHA256, h[:], sig); err != nil {
		t.Errorf("signature: %v", err)
	}
}

func replay(t *testing.T) *Provider {
	c := replayConfig
	c.PrivateKey = testKey(t)
	p, err := New("oci", c, cloudtest.Replay(t, "testdata/market.json").Client())
	if err != nil {
		t.Fatal(err)
	}
	return p
}

// TestMarket reads the recorded account: Ashburn alone, its shapes priced
// per OCPU and GB with the boot volume, the free A1 nodes at home and the
// free 10 TB of egress.
func TestMarket(t *testing.T) {
	cloudtest.Catalog(t, replay(t))
	p := replay(t)
	c, err := p.Catalog(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Locations) != 1 || c.Locations[0].ID != "us-ashburn-1" || c.Locations[0].Country != "US" {
		t.Errorf("locations %+v", c.Locations)
	}
	plans := map[string]cloud.Plan{}
	for _, pl := range c.Plans {
		plans[pl.ID] = pl
		if strings.Contains(pl.ID, ".E4.") || strings.Contains(pl.ID, ".E6.") {
			t.Errorf("plan %s of a shape the account may not launch", pl.ID)
		}
	}
	burst := plans["VM.Standard.E3.Flex-1c1g-b8"]
	if burst.NICMbps != 500 || burst.CPUs != 2 || burst.DedicatedCPU || burst.Arch != "amd64" || burst.MemoryMiB != 1024 {
		t.Errorf("burstable E3 %+v", burst)
	}
	if a1 := plans["VM.Standard.A1.Flex-2c2g"]; a1.NICMbps != 2000 || a1.CPUs != 2 || a1.Arch != "arm64" {
		t.Errorf("A1 2c2g %+v", a1)
	}
	offers := map[string]cloud.Offer{}
	for _, o := range c.Offers {
		offers[o.Plan] = o
		tr := o.Traffic
		if !tr.Metered || tr.Pool != cloud.PoolAccount || tr.Included != 0 || tr.PoolIncluded != 10240e9 || tr.OveragePerGB != (cloud.Money{Amount: 0.0085, Currency: "USD"}) {
			t.Errorf("%s traffic %+v", o.Plan, tr)
		}
	}
	// 1/8 of an OCPU at $0.025, a GB at $0.0015 and 47 GB of boot volume
	// at $0.0255 and 10 VPUs at $0.0017 a GB-month, an hour.
	want := 0.125*0.025 + 0.0015 + 47*(0.0255+10*0.0017)/730
	if got := offers["VM.Standard.E3.Flex-1c1g-b8"].Terms[0].Rate.Amount * 3600; math.Abs(got-want) > 1e-9 {
		t.Errorf("burstable E3 at $%.6f an hour, want $%.6f", got, want)
	}
	var free []string
	for id, o := range offers {
		if strings.HasSuffix(id, "-free") {
			free = append(free, id)
			if o.Terms[0].Name != "always-free" || o.Terms[0].Rate.Amount != 0 {
				t.Errorf("%s terms %+v", id, o.Terms)
			}
		}
	}
	slices.Sort(free)
	if !slices.Equal(free, []string{"VM.Standard.A1.Flex-1c1g-free", "VM.Standard.A1.Flex-2c2g-free"}) {
		t.Errorf("free plans %v", free)
	}

	a, err := p.Availability(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	limits := map[string]int64{}
	for _, q := range a.Quotas {
		if q.Resource != cloud.ResourceCPUs || q.Location != "us-ashburn-1" || len(q.Plans) == 0 {
			t.Errorf("quota %+v", q)
			continue
		}
		limits[q.Plans[len(q.Plans)-1]] = q.Limit
	}
	// E3's 16 cores in each AD, A1's 16 in the region, and its free 2.
	for id, want := range map[string]int64{"VM.Standard.E3.Flex-1c1g-b8": 96, "VM.Standard.A1.Flex-2c2g-free": 2} {
		if limits[id] != want {
			t.Errorf("quota of %s: %d vCPUs, want %d", id, limits[id], want)
		}
	}
	for _, q := range a.Quotas {
		if slices.Contains(q.Plans, "VM.Standard.A1.Flex-1c1g") && q.Limit != 16 {
			t.Errorf("A1 quota %+v, want 16 vCPUs", q)
		}
	}
}
