// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"context"
	"errors"
	"sync"
	"time"
)

// TTLs are how long Cached keeps each kind of market data.
type TTLs struct {
	Catalog      time.Duration
	Availability time.Duration
	Usage        time.Duration
}

// DefaultTTLs keep a catalog for hours and the rest for minutes.
var DefaultTTLs = TTLs{
	Catalog:      6 * time.Hour,
	Availability: 5 * time.Minute,
	Usage:        5 * time.Minute,
}

// Cached wraps p so each kind of market data is fetched at most once per
// TTL. Callers share the results and must not modify them.
func Cached(p Provider, ttl TTLs) Provider {
	return &cached{Provider: p, ttl: ttl}
}

type cached struct {
	Provider
	ttl          TTLs
	catalog      memo[*Catalog]
	availability memo[*Availability]
	usage        memo[*Usage]
}

func (c *cached) Catalog(ctx context.Context) (*Catalog, error) {
	return c.catalog.get(ctx, c.ttl.Catalog, c.Provider.Catalog)
}

func (c *cached) Availability(ctx context.Context) (*Availability, error) {
	return c.availability.get(ctx, c.ttl.Availability, c.Provider.Availability)
}

func (c *cached) Usage(ctx context.Context) (*Usage, error) {
	return c.usage.get(ctx, c.ttl.Usage, c.Provider.Usage)
}

func (c *cached) Create(ctx context.Context, spec NodeSpec) (*Node, error) {
	defer c.availability.reset()
	defer c.usage.reset()
	n, err := c.Provider.Create(ctx, spec)
	if errors.Is(err, ErrPriceChanged) {
		c.catalog.reset()
	}
	return n, err
}

func (c *cached) Delete(ctx context.Context, id string) error {
	defer c.availability.reset()
	defer c.usage.reset()
	return c.Provider.Delete(ctx, id)
}

type memo[T any] struct {
	mu sync.Mutex
	v  T
	at time.Time
}

func (m *memo[T]) get(ctx context.Context, ttl time.Duration, fetch func(context.Context) (T, error)) (T, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if !m.at.IsZero() && time.Since(m.at) < ttl {
		return m.v, nil
	}
	v, err := fetch(ctx)
	if err != nil {
		return v, err
	}
	m.v, m.at = v, time.Now()
	return v, nil
}

func (m *memo[T]) reset() {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.at = time.Time{}
}
