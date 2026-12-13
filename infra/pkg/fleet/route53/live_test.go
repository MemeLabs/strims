// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package route53

import (
	"testing"
	"time"

	"github.com/aws/aws-sdk-go-v2/service/route53"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

// TestLive runs the live check with the infra config's dns.relay_zone key,
// recording liveCassette.
func TestLive(t *testing.T) {
	c, err := cloud.LoadConfig(cloud.ConfigPath())
	if err != nil {
		t.Fatal(err)
	}
	e, ok := c.DNS["relay_zone"]
	if !ok {
		t.Fatalf("no dns.relay_zone in %s", cloud.ConfigPath())
	}
	rec := cloudtest.Record(t, liveCassette, &cloudtest.Scrubber{Kept: liveKept()})
	client, err := Open(&e, func(o *route53.Options) { o.HTTPClient = rec.Client() })
	if err != nil {
		t.Fatal(err)
	}
	liveCheck(t, client, 10*time.Second)
}
