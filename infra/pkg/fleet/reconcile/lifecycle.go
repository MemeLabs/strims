// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package reconcile

import (
	"cmp"
	"context"
	"errors"
	"slices"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// namesKey backs off the names after a failed update.
const namesKey = "names"

// lifecycle names the running relays without their own names, unlocks the
// kept relays that are locked, and forgets the leftovers whatever the
// controller wants. It fails only when ctx ends.
func (r *Reconciler) lifecycle(ctx context.Context, w World, d *fleet.Desired, raw *fleet.Telemetry) error {
	now := w.Now()
	relays := slices.Clone(raw.Relays)
	slices.SortFunc(relays, func(a, b fleet.RelayReport) int { return compareRelays(a.ID, b.ID) })
	live := func(rr *fleet.RelayReport) bool {
		return rr.State == cloud.StateRunning && r.deletes[rr.ID] == nil
	}
	var name []fleet.RelayID
	for i := range relays {
		rr := &relays[i]
		if !rr.Named && live(rr) && r.names[rr.ID] == nil && !r.waiting(nameKey(rr.ID), now) {
			name = append(name, rr.ID)
		}
	}
	if err := r.setNamed(ctx, w, name); err != nil {
		return err
	}
	for i := range relays {
		rr := &relays[i]
		if rr.Unbooted && rr.Name != "" && rr.State != cloud.StateDeleting && rr.State != cloud.StateFailed &&
			r.deletes[rr.ID] == nil && d.Keep[rr.ID] && r.boots[rr.ID] == nil {
			if err := r.boot(ctx, w, rr); err != nil {
				return err
			}
		}
	}
	for i := range relays {
		rr := &relays[i]
		if rr.Locked && live(rr) && d.Keep[rr.ID] && r.unlocks[rr.ID] == nil {
			if err := r.unlock(ctx, w, rr.ID); err != nil {
				return err
			}
		}
	}
	left := slices.Clone(raw.Leftovers)
	slices.SortFunc(left, func(a, b fleet.Leftover) int { return cmp.Compare(a.Name, b.Name) })
	for _, l := range left {
		if r.forgets[l.Name] == nil {
			if err := r.forget(ctx, w, l); err != nil {
				return err
			}
		}
	}
	return nil
}

// setNamed names ids in one update, unless the names are backing off. A
// relay's own failure backs it off, and a failed update the names.
func (r *Reconciler) setNamed(ctx context.Context, w World, ids []fleet.RelayID) error {
	now := w.Now()
	if len(ids) == 0 || r.waiting(namesKey, now) {
		return nil
	}
	if r.Frozen {
		for _, id := range ids {
			r.log(Action{At: now, Kind: Name, Relay: id, Held: "frozen"})
		}
		return nil
	}
	failed, err := w.Lifecycle().SetNamed(ctx, ids)
	for _, id := range ids {
		a := Action{At: now, Kind: Name, Relay: id}
		if a.Err = failed[id]; a.Err == nil {
			a.Err = err
		}
		r.log(a)
	}
	switch {
	case err != nil && ctx.Err() != nil:
		return ctx.Err()
	case err != nil:
		r.fail(namesKey, now, r.Backoff, r.MaxBackoff)
		return nil
	}
	r.ok(namesKey)
	for _, id := range ids {
		switch ferr := failed[id]; {
		case ferr == nil:
			r.ok(nameKey(id))
			r.names[id] = &flight{want: true, at: now}
		case errors.Is(ferr, cloud.ErrNotFound):
		default:
			r.fail(nameKey(id), now, r.Backoff, r.MaxBackoff)
		}
	}
	return nil
}

func (r *Reconciler) boot(ctx context.Context, w World, rr *fleet.RelayReport) error {
	now := w.Now()
	if r.waiting(bootKey(rr.ID), now) || r.waiting(accountKey(rr.ID.Account), now) {
		return nil
	}
	a := Action{At: now, Kind: Boot, Relay: rr.ID}
	if r.Frozen {
		a.Held = "frozen"
		r.log(a)
		return nil
	}
	p := w.Accounts().Get(rr.ID.Account)
	if p == nil {
		return nil
	}
	_, err := p.Create(ctx, cloud.NodeSpec{Name: rr.Name, Location: rr.Location, Plan: rr.Plan, Term: rr.Term})
	if errors.Is(err, cloud.ErrExists) {
		err = nil
	}
	a.Err = err
	r.log(a)
	switch {
	case err == nil:
		r.ok(bootKey(rr.ID), accountKey(rr.ID.Account))
		r.boots[rr.ID] = &flight{want: true, at: now}
	case ctx.Err() != nil:
		return ctx.Err()
	case errors.Is(err, cloud.ErrNotFound):
	default:
		r.fail(bootKey(rr.ID), now, r.Backoff, r.MaxBackoff)
		r.fail(accountKey(rr.ID.Account), now, r.Backoff, r.MaxBackoff)
	}
	return nil
}

func (r *Reconciler) unlock(ctx context.Context, w World, id fleet.RelayID) error {
	now := w.Now()
	if r.waiting(unlockKey(id), now) {
		return nil
	}
	a := Action{At: now, Kind: Unlock, Relay: id}
	if r.Frozen {
		a.Held = "frozen"
		r.log(a)
		return nil
	}
	err := w.Lifecycle().Unlock(ctx, id)
	a.Err = err
	r.log(a)
	switch {
	case err == nil:
		r.ok(unlockKey(id))
		r.unlocks[id] = &flight{want: true, at: now}
	case ctx.Err() != nil:
		return ctx.Err()
	case errors.Is(err, cloud.ErrNotFound):
	default:
		r.fail(unlockKey(id), now, r.Backoff, r.MaxBackoff)
	}
	return nil
}

func (r *Reconciler) forget(ctx context.Context, w World, l fleet.Leftover) error {
	now := w.Now()
	if r.waiting(leftoverKey(l.Name), now) {
		return nil
	}
	a := Action{At: now, Kind: Forget, Leftover: &l}
	if r.Frozen {
		a.Held = "frozen"
		r.log(a)
		return nil
	}
	err := w.Lifecycle().Forget(ctx, l)
	a.Err = err
	r.log(a)
	switch {
	case err == nil:
		r.ok(leftoverKey(l.Name))
		r.forgets[l.Name] = &flight{want: true, at: now}
	case ctx.Err() != nil:
		return ctx.Err()
	default:
		r.fail(leftoverKey(l.Name), now, r.Backoff, r.MaxBackoff)
	}
	return nil
}
