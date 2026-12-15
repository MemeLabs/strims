// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"errors"
	"fmt"
	"time"
)

var (
	ErrNotFound = errors.New("cloud: not found")
	ErrExists   = errors.New("cloud: node exists")
	// ErrQuota is a refusal for an account or region limit.
	ErrQuota = errors.New("cloud: quota exceeded")
	// ErrSoldOut is a refusal for a plan the location can't supply now.
	ErrSoldOut = errors.New("cloud: sold out")
	// ErrPriceChanged is a refusal for an offer whose order costs more than
	// its catalog says.
	ErrPriceChanged = errors.New("cloud: price changed")
	ErrRateLimited  = errors.New("cloud: rate limited")
	// ErrUnmanaged is a refusal to change a node this package didn't create.
	ErrUnmanaged   = errors.New("cloud: node is not managed")
	ErrUnsupported = errors.New("cloud: unsupported")
)

// RateLimitError is ErrRateLimited with the vendor's retry delay.
type RateLimitError struct {
	RetryAfter time.Duration
	Err        error
}

func (e *RateLimitError) Error() string {
	return fmt.Sprintf("%v: retry after %s: %v", ErrRateLimited, e.RetryAfter, e.Err)
}

func (e *RateLimitError) Is(target error) bool { return target == ErrRateLimited }

func (e *RateLimitError) Unwrap() error { return e.Err }

// StateError is a node that can no longer reach the state waited for.
type StateError struct {
	Node *Node
}

func (e *StateError) Error() string {
	return fmt.Sprintf("cloud: node %s is %s", e.Node.ID, e.Node.State)
}
