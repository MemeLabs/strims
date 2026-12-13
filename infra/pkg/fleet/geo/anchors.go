// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:generate go run ./anchorgen

package geo

import "math"

// Anchor is a point the relays' DNS name answers from: a relay answers from
// the anchor nearest its location.
type Anchor struct{ Lat, Lng float64 }

// MaxAnchors is Route53's quota of geoproximity records per name and type.
const MaxAnchors = 30

// MaxAnchorKm is the farthest a location may be from its anchor.
const MaxAnchorKm = 300

// AnchorOf is the anchor nearest a point.
func AnchorOf(lat, lng float64) Anchor {
	a, _ := nearest(Anchors, lat, lng)
	return a
}

// nearest is the first of as nearest a point, and its distance.
func nearest(as []Anchor, lat, lng float64) (Anchor, float64) {
	best, bestKm := Anchor{}, math.Inf(1)
	for _, a := range as {
		if d := GreatCircleKm(lat, lng, a.Lat, a.Lng); d < bestKm {
			best, bestKm = a, d
		}
	}
	return best, bestKm
}
