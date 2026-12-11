// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloudtest

import (
	"os"
	"sort"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"gopkg.in/yaml.v3"
)

// SSHKey is the public half of a key whose private half was discarded.
const SSHKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEzrNmV86s4nf/JI9FKpHtL+ZGpxdu/SQUrh+SBmhG3x cloudtest"

// LifecycleSpec is the node Lifecycle runs against live accounts.
func LifecycleSpec(location, plan string) cloud.NodeSpec {
	return cloud.NodeSpec{
		Name:     "cloudtest-lifecycle",
		Location: location,
		Plan:     plan,
		SSHKeys:  []string{SSHKey},
		UserData: []byte("#cloud-config\n"),
		Labels:   map[string]string{"strims.gg/cloudtest": "create"},
	}
}

// LiveEntry is the config entry of the provider $STRIMS_CLOUD_PROVIDER names,
// or of the first with driver.
func LiveEntry(t testing.TB, driver string) (string, *yaml.Node) {
	c, err := cloud.LoadConfig(cloud.ConfigPath())
	if err != nil {
		t.Fatal(err)
	}
	names := make([]string, 0, len(c.Providers))
	for name := range c.Providers {
		names = append(names, name)
	}
	sort.Strings(names)
	want := os.Getenv("STRIMS_CLOUD_PROVIDER")
	for _, name := range names {
		e := c.Providers[name]
		var common cloud.Common
		if err := e.Decode(&common); err != nil {
			t.Fatal(err)
		}
		if common.Driver == driver && (want == "" || want == name) {
			return name, &e
		}
	}
	t.Fatalf("no %s provider in %s", driver, cloud.ConfigPath())
	return "", nil
}
