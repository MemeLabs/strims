// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package drivers registers every cloud driver.
package drivers

import (
	_ "github.com/MemeLabs/strims/infra/pkg/cloud/hetzner"
	_ "github.com/MemeLabs/strims/infra/pkg/cloud/ovh"
	_ "github.com/MemeLabs/strims/infra/pkg/cloud/vultr"
)
