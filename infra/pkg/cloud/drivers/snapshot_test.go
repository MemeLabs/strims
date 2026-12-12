// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package drivers

import (
	"bytes"
	"context"
	"flag"
	"os"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/MemeLabs/strims/infra/pkg/cloud/hetzner"
	"github.com/MemeLabs/strims/infra/pkg/cloud/ovh"
	"github.com/MemeLabs/strims/infra/pkg/cloud/vultr"
	"github.com/hetznercloud/hcloud-go/v2/hcloud"
)

var update = flag.Bool("update", false, "rewrite the snapshot from the market cassettes")

// recorded is when the market cassettes were recorded.
var recorded = time.Date(2026, 12, 11, 12, 0, 0, 0, time.UTC)

const snapshotPath = "../snapshots/2026-12-11.json"

// TestSnapshot checks the committed snapshot is what the drivers read from
// their market cassettes.
func TestSnapshot(t *testing.T) {
	ovhProvider := func(name, cassette, endpoint string) cloud.Provider {
		p, err := ovh.New(name, ovh.Config{ClientID: "id", ClientSecret: "secret", Endpoint: endpoint},
			cloudtest.Replay(t, cassette).Client())
		if err != nil {
			t.Fatal(err)
		}
		return p
	}
	raw := []cloud.Provider{
		hetzner.New("hetzner", nil, hcloud.WithToken("test"),
			hcloud.WithHTTPClient(cloudtest.Replay(t, "../hetzner/testdata/market.json").Client())),
		ovhProvider("ovh_ca", "../ovh/testdata/market_ca.json", "ovh-ca"),
		ovhProvider("ovh_us", "../ovh/testdata/market_us.json", "ovh-us"),
		vultr.New("vultr", "test", nil, cloudtest.Replay(t, "../vultr/testdata/market.json").Client()),
	}
	ps := &cloud.Providers{FX: cloud.FX{Base: "USD"}}
	for _, p := range raw {
		ps.List = append(ps.List, cloud.Calibrated(p, cloud.DefaultCalibration))
	}
	s, err := cloud.TakeSnapshot(context.Background(), ps, recorded)
	if err != nil {
		t.Fatal(err)
	}
	for i := range s.Accounts {
		s.Accounts[i].Catalog.AsOf = recorded
		s.Accounts[i].Availability.AsOf = recorded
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
