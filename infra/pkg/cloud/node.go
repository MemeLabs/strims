// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	"errors"
	"net/netip"
	"time"
)

// ManagedLabel marks a node this package created, where the vendor keeps labels.
const ManagedLabel = "strims.gg/managed"

// DefaultImage is the image a NodeSpec without one boots.
const DefaultImage = "ubuntu-24.04"

// State is a node's lifecycle state.
type State string

const (
	StateUnknown      State = "unknown"
	StateProvisioning State = "provisioning"
	StateRunning      State = "running"
	StateStopped      State = "stopped"
	StateDeleting     State = "deleting"
	StateFailed       State = "failed"
)

// Node is a server in a vendor account.
type Node struct {
	Provider string
	ID       string
	Name     string
	Location string
	Plan     string
	State    State
	IPv4     []netip.Addr
	IPv6     []netip.Addr
	Labels   map[string]string
	// Managed is true for nodes this package created.
	Managed   bool
	CreatedAt time.Time
	// Term is the name of the Term the node is billed on.
	Term string
	// PaidThrough is when the node's current billing increment ends.
	PaidThrough time.Time
	// Unbooted is set on a delivered node that waits for its spec: Create
	// with its name boots it.
	Unbooted bool
}

// NodeSpec is what Create builds.
type NodeSpec struct {
	Name     string
	Location string
	Plan     string
	// Term is a Term name of the offer; empty is its first.
	Term string
	// Image is empty for DefaultImage.
	Image string
	// SSHKeys are authorized public keys in authorized_keys format.
	SSHKeys  []string
	UserData []byte
	Labels   map[string]string
	// NoIPv4 needs Features.IPv6Only.
	NoIPv4 bool
	// Firewall is a vendor firewall's name; it needs Features.Firewall.
	Firewall string
}

// Poller paces polls: each delay is half again the last, up to Max.
type Poller struct {
	Delay time.Duration
	Max   time.Duration
}

// DefaultPoller paces polls of vendor APIs.
var DefaultPoller = Poller{Delay: 2 * time.Second, Max: 15 * time.Second}

// WaitRunning is DefaultPoller.WaitRunning.
func WaitRunning(ctx context.Context, nodes Nodes, id string) (*Node, time.Duration, error) {
	return DefaultPoller.WaitRunning(ctx, nodes, id)
}

// WaitRunning polls Get until the node runs and returns it with the time
// waited.
func (p Poller) WaitRunning(ctx context.Context, nodes Nodes, id string) (*Node, time.Duration, error) {
	start := time.Now()
	delay := p.Delay
	for {
		n, err := nodes.Get(ctx, id)
		var rl *RateLimitError
		switch {
		case errors.As(err, &rl):
			delay = max(delay, rl.RetryAfter)
		case err != nil:
			return nil, time.Since(start), err
		case n.State == StateRunning:
			return n, time.Since(start), nil
		case n.State == StateFailed || n.State == StateDeleting:
			return n, time.Since(start), &StateError{Node: n}
		}
		if err := p.Sleep(ctx, delay); err != nil {
			return n, time.Since(start), err
		}
		delay = min(delay*3/2, p.Max)
	}
}

// Sleep waits d or until ctx ends.
func (p Poller) Sleep(ctx context.Context, d time.Duration) error {
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-time.After(d):
		return nil
	}
}
