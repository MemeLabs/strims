// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package production

import (
	"context"
	"fmt"
	"strings"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

// scoped is an account as the fleet holds it: its nodes are those the cloud
// package made with the fleet's prefix on their names, and the others don't
// exist. Names reach the fleet without the prefix.
type scoped struct {
	cloud.Provider
	prefix string
}

func scope(ps *cloud.Providers, prefix string) *cloud.Providers {
	out := &cloud.Providers{FX: ps.FX}
	for _, p := range ps.List {
		out.List = append(out.List, &scoped{Provider: p, prefix: prefix})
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

func (s *scoped) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	spec.Name = s.prefix + spec.Name
	n, err := s.Provider.Create(ctx, spec)
	if n == nil {
		return nil, err
	}
	// A name an outsider holds is no buy of the fleet's done.
	c, ok := s.ours(n)
	if !ok {
		return nil, fmt.Errorf("production: %s has a node named %s that isn't the fleet's", s.Name(), n.Name)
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
		return nil, fmt.Errorf("production: %s node %s isn't the fleet's: %w", s.Name(), id, cloud.ErrNotFound)
	}
	return c, nil
}

func (s *scoped) List(ctx context.Context) ([]*cloud.Node, error) {
	ns, err := s.Provider.List(ctx)
	if err != nil {
		return nil, err
	}
	var out []*cloud.Node
	for _, n := range ns {
		if c, ok := s.ours(n); ok {
			out = append(out, c)
		}
	}
	return out, nil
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
