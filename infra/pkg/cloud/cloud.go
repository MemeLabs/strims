// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package cloud is node CRUD and market data over hosting vendors' APIs.
package cloud

import "context"

// Vendor names a hosting vendor's API.
type Vendor string

const (
	Hetzner Vendor = "hetzner"
	OCI     Vendor = "oci"
	OVH     Vendor = "ovh"
	Vultr   Vendor = "vultr"
)

// Provider is one configured vendor account.
type Provider interface {
	// Name is the account's key in the config.
	Name() string
	Vendor() Vendor
	Features() Features
	Nodes
	Market
}

// Features are the optional parts of NodeSpec and Nodes a provider honours.
type Features struct {
	Labels         bool
	Firewall       bool
	PrivateNetwork bool
	IPv6Only       bool
}

// Nodes is CRUD over an account's nodes.
type Nodes interface {
	// Create returns once the vendor has accepted the node. A node already
	// named spec.Name is returned with ErrExists, booted from spec first if
	// it is Unbooted.
	Create(ctx context.Context, spec NodeSpec) (*Node, error)
	Get(ctx context.Context, id string) (*Node, error)
	// List returns every node in the account, managed or not.
	List(ctx context.Context) ([]*Node, error)
	// SetLabels replaces a managed node's labels.
	SetLabels(ctx context.Context, id string, labels map[string]string) (*Node, error)
	// Delete removes a managed node.
	Delete(ctx context.Context, id string) error
}

// Market is what an account can tell a planner about buying nodes.
type Market interface {
	Catalog(ctx context.Context) (*Catalog, error)
	Availability(ctx context.Context) (*Availability, error)
	Usage(ctx context.Context) (*Usage, error)
}
