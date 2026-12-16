// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package drivers

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/rsa"
	"crypto/x509"
	"encoding/pem"
	"flag"
	"os"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/MemeLabs/strims/infra/pkg/cloud/hetzner"
	"github.com/MemeLabs/strims/infra/pkg/cloud/oci"
	"github.com/MemeLabs/strims/infra/pkg/cloud/ovh"
	"github.com/MemeLabs/strims/infra/pkg/cloud/vultr"
	"github.com/hetznercloud/hcloud-go/v2/hcloud"
)

var update = flag.Bool("update", false, "rewrite the snapshot from the market cassettes")

// recorded* are when the market cassettes were recorded.
var (
	recorded1211 = time.Date(2026, 12, 11, 12, 0, 0, 0, time.UTC)
	recorded1214 = time.Date(2026, 12, 14, 23, 50, 0, 0, time.UTC)
	recorded1216 = time.Date(2026, 12, 16, 10, 18, 0, 0, time.UTC)
)

// market is an account read from its market cassette, with the limits
// its API doesn't report.
type market struct {
	asOf   time.Time
	open   func(t *testing.T) cloud.Provider
	limits map[cloud.Resource]int64
}

func ovhMarket(name, cassette, endpoint string) market {
	return market{asOf: recorded1211, open: func(t *testing.T) cloud.Provider {
		p, err := ovh.New(name, ovh.Config{ClientID: "id", ClientSecret: "secret", Endpoint: endpoint},
			cloudtest.Replay(t, cassette).Client())
		if err != nil {
			t.Fatal(err)
		}
		return p
	}}
}

func vpsMarket(name, cassette, endpoint string) market {
	return market{asOf: recorded1214, open: func(t *testing.T) cloud.Provider {
		p, err := ovh.NewVPS(name, ovh.VPSConfig{ClientID: "id", ClientSecret: "secret", Endpoint: endpoint},
			cloudtest.Replay(t, cassette).Client())
		if err != nil {
			t.Fatal(err)
		}
		return p
	}}
}

func ociMarket(name, cassette string) market {
	return market{asOf: recorded1216, open: func(t *testing.T) cloud.Provider {
		k, err := rsa.GenerateKey(rand.Reader, 2048)
		if err != nil {
			t.Fatal(err)
		}
		der, err := x509.MarshalPKCS8PrivateKey(k)
		if err != nil {
			t.Fatal(err)
		}
		p, err := oci.New(name, oci.Config{
			Tenancy: "ocid1.tenancy.oc1..tenancy", User: "ocid1.user.oc1..user",
			Fingerprint: "00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00", Region: "us-ashburn-1",
			Compartment: "ocid1.compartment.oc1..compartment",
			PrivateKey:  string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der})),
		}, cloudtest.Replay(t, cassette).Client())
		if err != nil {
			t.Fatal(err)
		}
		return p
	}}
}

// accounts are the snapshot's.
var accounts = []market{
	{asOf: recorded1211, open: func(t *testing.T) cloud.Provider {
		return hetzner.New("hetzner", nil, hcloud.WithToken("test"),
			hcloud.WithHTTPClient(cloudtest.Replay(t, "../hetzner/testdata/market.json").Client()))
	}, limits: map[cloud.Resource]int64{cloud.ResourceSharedCPUs: 31, cloud.ResourceDedicatedCPUs: 21}},
	ociMarket("oci", "../oci/testdata/market.json"),
	ovhMarket("ovh_ca", "../ovh/testdata/market_ca.json", "ovh-ca"),
	vpsMarket("ovh_ca_vps", "../ovh/testdata/vps_market_ca.json", "ovh-ca"),
	ovhMarket("ovh_us", "../ovh/testdata/market_us.json", "ovh-us"),
	vpsMarket("ovh_us_vps", "../ovh/testdata/vps_market_us.json", "ovh-us"),
	{asOf: recorded1211, open: func(t *testing.T) cloud.Provider {
		return vultr.New("vultr", "test", nil, cloudtest.Replay(t, "../vultr/testdata/market.json").Client())
	}},
}

const snapshotPath = "../snapshots/2026-12-16.json"

// TestSnapshot checks the committed snapshot is what the drivers read from
// their market cassettes.
func TestSnapshot(t *testing.T) {
	ps := &cloud.Providers{FX: cloud.FX{Base: "USD"}}
	for _, m := range accounts {
		ps.List = append(ps.List, cloud.Calibrated(m.open(t), cloud.DefaultCalibration))
	}
	s, err := cloud.TakeSnapshot(context.Background(), ps, recorded1216)
	if err != nil {
		t.Fatal(err)
	}
	for i, m := range accounts {
		s.Accounts[i].Catalog.AsOf = m.asOf
		s.Accounts[i].Availability.AsOf = m.asOf
		if m.limits != nil {
			s.Accounts[i].Availability.Quotas = cloud.ConfigQuotas(m.limits, nil, s.Accounts[i].Catalog.Plans)
		}
	}
	var b bytes.Buffer
	if err := s.WriteJSON(&b); err != nil {
		t.Fatal(err)
	}
	if *update {
		if err := os.WriteFile(snapshotPath, b.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(snapshotPath)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(b.Bytes(), want) {
		t.Errorf("%s differs from the cassettes' snapshot; rerun with -update", snapshotPath)
	}
}
