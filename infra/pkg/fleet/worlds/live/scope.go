// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package live

import (
	"context"
	"errors"
	"fmt"
	"maps"
	"regexp"
	"slices"
	"strings"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53"
)

// scoped is an account as the fleet holds it: its nodes are those the cloud
// package made with the fleet's prefix, "relay-<env>-", on their names, and
// the others don't exist. Names reach the fleet without the prefix. Its buys
// boot from boot, and so do its nodes found Unbooted.
type scoped struct {
	cloud.Provider
	prefix string
	boot   Boot
}

func scope(ps *cloud.Providers, prefix string, boot Boot) *cloud.Providers {
	out := &cloud.Providers{FX: ps.FX}
	for _, p := range ps.List {
		out.List = append(out.List, &scoped{Provider: p, prefix: prefix, boot: boot})
	}
	return out
}

// ours is n with its prefix stripped, if it is the fleet's.
func (s *scoped) ours(n *cloud.Node) (*cloud.Node, bool) {
	if n == nil || !n.Managed {
		return nil, false
	}
	name, ok := strings.CutPrefix(n.Name, s.prefix)
	if !ok {
		return nil, false
	}
	c := *n
	c.Name = name
	return &c, true
}

var label = regexp.MustCompile(`^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$`)

// relayName is whether n can name a relay: its cluster node and its own DNS
// label, not one of a routing group's.
func relayName(n string) bool { return label.MatchString(n) && !route53.Group(n) }

func (s *scoped) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	name := spec.Name
	spec.Name = s.prefix + name
	if !relayName(name) || !label.MatchString(spec.Name) {
		return nil, fmt.Errorf("live: %q can't name a relay", name)
	}
	if spec.UserData == nil && s.boot.UserData != "" {
		spec.UserData = []byte(strings.ReplaceAll(s.boot.UserData, "@NODE_NAME@", name))
	}
	spec.SSHKeys = slices.Concat(s.boot.SSHKeys, spec.SSHKeys)
	if len(s.boot.Labels) > 0 {
		labels := maps.Clone(s.boot.Labels)
		maps.Copy(labels, spec.Labels)
		spec.Labels = labels
	}
	n, err := s.Provider.Create(ctx, spec)
	if n == nil {
		return nil, err
	}
	// A name an outsider holds is no buy of the fleet's done.
	c, ok := s.ours(n)
	if !ok {
		return nil, fmt.Errorf("live: %s has a node named %s that isn't the fleet's", s.Name(), n.Name)
	}
	return c, err
}

func (s *scoped) Get(ctx context.Context, id string) (*cloud.Node, error) {
	n, err := s.Provider.Get(ctx, id)
	if err != nil {
		return nil, err
	}
	c, ok := s.ours(n)
	if !ok {
		return nil, fmt.Errorf("live: %s node %s isn't the fleet's: %w", s.Name(), id, cloud.ErrNotFound)
	}
	return s.booted(ctx, c), nil
}

func (s *scoped) List(ctx context.Context) ([]*cloud.Node, error) {
	ns, err := s.Provider.List(ctx)
	if err != nil {
		return nil, err
	}
	var out []*cloud.Node
	for _, n := range ns {
		if c, ok := s.ours(n); ok {
			out = append(out, s.booted(ctx, c))
		}
	}
	return out, nil
}

// booted is n booted from its spec if it waits for one; n as it was if the
// boot fails, for the next look to retry.
func (s *scoped) booted(ctx context.Context, n *cloud.Node) *cloud.Node {
	if !n.Unbooted {
		return n
	}
	b, err := s.Create(ctx, cloud.NodeSpec{Name: n.Name, Location: n.Location, Plan: n.Plan, Term: n.Term})
	if errors.Is(err, cloud.ErrExists) && b != nil && b.ID == n.ID {
		return b
	}
	return n
}

func (s *scoped) SetLabels(ctx context.Context, id string, labels map[string]string) (*cloud.Node, error) {
	if _, err := s.Get(ctx, id); err != nil {
		return nil, err
	}
	n, err := s.Provider.SetLabels(ctx, id, labels)
	if err != nil {
		return nil, err
	}
	c, _ := s.ours(n)
	return c, nil
}

func (s *scoped) Delete(ctx context.Context, id string) error {
	if _, err := s.Get(ctx, id); err != nil {
		return err
	}
	return s.Provider.Delete(ctx, id)
}
