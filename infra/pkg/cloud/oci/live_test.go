// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package oci

import (
	"encoding/json"
	"regexp"
	"strings"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

// live is the config's oci account, recording to cassette with its IDs
// and availability domain prefix scrubbed to replayConfig's.
func live(t *testing.T, cassette string) *Provider {
	_, entry := cloudtest.LiveEntry(t, "oci")
	var c Config
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	plain, err := New("oci", c, nil)
	if err != nil {
		t.Fatal(err)
	}
	fs, err := plain.flexes(t.Context(), c.Region)
	if err != nil {
		t.Fatal(err)
	}
	if len(fs) == 0 {
		t.Fatal("no flex shapes")
	}
	prefix, _, _ := strings.Cut(fs[0].ads[0], ":")
	rec := cloudtest.Record(t, cassette, &cloudtest.Scrubber{
		Replace: map[string]string{
			c.Tenancy:      replayConfig.Tenancy,
			c.User:         replayConfig.User,
			c.Compartment:  replayConfig.Compartment,
			c.Fingerprint:  replayConfig.Fingerprint,
			prefix + ":":   replayAD + ":",
			prefix + "%3A": replayAD + "%3A",
		},
		Bodies: map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
			regexp.MustCompile(`/20160918/shapes\?`): trimShapes,
		},
	})
	p, err := New("oci", c, rec.Client())
	if err != nil {
		t.Fatal(err)
	}
	return p
}

// trimShapes keeps the families' flex shapes and the fields read of them.
func trimShapes(b json.RawMessage) json.RawMessage {
	var all []shape
	if json.Unmarshal(b, &all) != nil {
		return b
	}
	kept := []shape{}
	for _, s := range all {
		if _, ok := families[s.Shape]; ok && s.IsFlexible {
			kept = append(kept, s)
		}
	}
	out, err := json.Marshal(kept)
	if err != nil {
		return b
	}
	return out
}

func TestLiveMarket(t *testing.T) {
	cloudtest.Catalog(t, live(t, "testdata/market.json"))
}
