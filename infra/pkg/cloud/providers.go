// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	"errors"
	"fmt"
	"sync"
)

// Providers are the accounts of one config.
type Providers struct {
	// List is sorted by name.
	List []Provider
	FX   FX
}

// Get returns the provider named name, or nil.
func (ps *Providers) Get(name string) Provider {
	for _, p := range ps.List {
		if p.Name() == name {
			return p
		}
	}
	return nil
}

// Gather calls f on every provider at once. A provider whose call fails is
// missing from the result and named in the joined error.
func Gather[T any](ctx context.Context, ps []Provider, f func(context.Context, Provider) (T, error)) (map[string]T, error) {
	var (
		mu   sync.Mutex
		wg   sync.WaitGroup
		res  = make(map[string]T, len(ps))
		errs []error
	)
	for _, p := range ps {
		wg.Go(func() {
			v, err := f(ctx, p)
			mu.Lock()
			defer mu.Unlock()
			if err != nil {
				errs = append(errs, fmt.Errorf("%s: %w", p.Name(), err))
				return
			}
			res[p.Name()] = v
		})
	}
	wg.Wait()
	return res, errors.Join(errs...)
}

// ConfigQuotas are account-wide quotas with limits from the config and use
// counted over nodes.
func ConfigQuotas(limits map[Resource]int64, nodes []*Node, plans []Plan) []Quota {
	byID := make(map[string]Plan, len(plans))
	for _, p := range plans {
		byID[p.ID] = p
	}
	used := map[Resource]int64{}
	for _, n := range nodes {
		used[ResourceInstances]++
		if len(n.IPv4) > 0 {
			used[ResourceIPv4]++
		}
		if p, ok := byID[n.Plan]; ok {
			for _, r := range []Resource{ResourceCPUs, ResourceSharedCPUs, ResourceDedicatedCPUs, ResourceMemoryMiB} {
				used[r] += p.Uses(r)
			}
		}
	}
	var qs []Quota
	for _, r := range []Resource{ResourceInstances, ResourceCPUs, ResourceSharedCPUs, ResourceDedicatedCPUs, ResourceMemoryMiB, ResourceIPv4} {
		if limit, ok := limits[r]; ok {
			qs = append(qs, Quota{Resource: r, Limit: limit, Used: used[r], FromConfig: true})
		}
	}
	return qs
}
