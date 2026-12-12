// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package geo is where viewers and relays are and the round trips between
// them: strims-wan's cities, their RTTs and its audience and access mixes.
package geo

import (
	"math"
	"time"
)

// City is a row of the RTT table.
type City int

const (
	NewYork City = iota
	Toronto
	Chicago
	Dallas
	LosAngeles
	Seattle
	SaoPaulo
	London
	Amsterdam
	Frankfurt
	Stockholm
	Warsaw
	Johannesburg
	Mumbai
	Singapore
	Tokyo
	Sydney
)

// Cities lists every city in table order.
var Cities = []City{
	NewYork, Toronto, Chicago, Dallas, LosAngeles, Seattle, SaoPaulo, London, Amsterdam,
	Frankfurt, Stockholm, Warsaw, Johannesburg, Mumbai, Singapore, Tokyo, Sydney,
}

type cityInfo struct {
	name   string
	region string
	lat    float64
	lng    float64
	// utc is the standard time's offset in hours.
	utc float64
}

var info = [...]cityInfo{
	{"new-york", "north-america", 40.71, -74.01, -5},
	{"toronto", "north-america", 43.65, -79.38, -5},
	{"chicago", "north-america", 41.88, -87.63, -6},
	{"dallas", "north-america", 32.78, -96.80, -6},
	{"los-angeles", "north-america", 34.05, -118.24, -8},
	{"seattle", "north-america", 47.61, -122.33, -8},
	{"sao-paulo", "south-america", -23.55, -46.63, -3},
	{"london", "europe", 51.51, -0.13, 0},
	{"amsterdam", "europe", 52.37, 4.90, 1},
	{"frankfurt", "europe", 50.11, 8.68, 1},
	{"stockholm", "europe", 59.33, 18.07, 1},
	{"warsaw", "europe", 52.23, 21.01, 1},
	{"johannesburg", "africa", -26.20, 28.05, 2},
	{"mumbai", "asia", 19.08, 72.88, 5.5},
	{"singapore", "asia", 1.35, 103.82, 8},
	{"tokyo", "asia", 35.68, 139.69, 9},
	{"sydney", "oceania", -33.87, 151.21, 10},
}

// rttMS is the RTT table in milliseconds, rows and columns in Cities order.
var rttMS = [17][17]uint16{
	//NYC TOR CHI DAL LAX SEA SAO LON AMS FRA STO WAW JNB BOM SIN TYO SYD
	{2, 12, 19, 38, 66, 70, 118, 72, 78, 86, 100, 104, 232, 190, 235, 165, 205},
	{12, 2, 15, 40, 66, 66, 130, 84, 90, 96, 110, 115, 245, 205, 225, 160, 210},
	{19, 15, 2, 26, 52, 52, 135, 88, 95, 100, 115, 120, 250, 210, 220, 145, 190},
	{38, 40, 26, 2, 36, 58, 140, 108, 115, 120, 135, 140, 270, 230, 205, 135, 176},
	{66, 66, 52, 36, 2, 27, 170, 138, 142, 148, 160, 165, 290, 235, 172, 102, 140},
	{70, 66, 52, 58, 27, 2, 185, 138, 145, 150, 155, 165, 290, 230, 165, 92, 165},
	{118, 130, 135, 140, 170, 185, 2, 185, 195, 200, 215, 220, 330, 305, 330, 260, 310},
	{72, 84, 88, 108, 138, 138, 185, 2, 7, 14, 32, 37, 160, 115, 165, 225, 265},
	{78, 90, 95, 115, 142, 145, 195, 7, 2, 8, 24, 27, 165, 120, 160, 230, 270},
	{86, 96, 100, 120, 148, 150, 200, 14, 8, 2, 22, 20, 170, 112, 158, 230, 265},
	{100, 110, 115, 135, 160, 155, 215, 32, 24, 22, 2, 22, 190, 140, 180, 245, 290},
	{104, 115, 120, 140, 165, 165, 220, 37, 27, 20, 22, 2, 195, 135, 180, 245, 290},
	{232, 245, 250, 270, 290, 290, 330, 160, 165, 170, 190, 195, 2, 125, 235, 300, 300},
	{190, 205, 210, 230, 235, 230, 305, 115, 120, 112, 140, 135, 125, 2, 60, 125, 155},
	{235, 225, 220, 205, 172, 165, 330, 165, 160, 158, 180, 180, 235, 60, 2, 70, 92},
	{165, 160, 145, 135, 102, 92, 260, 225, 230, 230, 245, 245, 300, 125, 70, 2, 110},
	{205, 210, 190, 176, 140, 165, 310, 265, 270, 265, 290, 290, 300, 155, 92, 110, 2},
}

func (c City) Name() string   { return info[c].name }
func (c City) String() string { return info[c].name }

// Region is the city's continent-scale region.
func (c City) Region() string { return info[c].region }

// Coords are latitude and longitude in degrees.
func (c City) Coords() (lat, lng float64) { return info[c].lat, info[c].lng }

// UTCOffset is the city's standard time offset from UTC.
func (c City) UTCOffset() time.Duration { return time.Duration(info[c].utc * float64(time.Hour)) }

// RTT is the round trip between servers in the two cities.
func (c City) RTT(o City) time.Duration { return time.Duration(rttMS[c][o]) * time.Millisecond }

// CityNamed returns the city named name.
func CityNamed(name string) (City, bool) {
	for _, c := range Cities {
		if c.Name() == name {
			return c, true
		}
	}
	return 0, false
}

// GreatCircleKm is the haversine distance between two points.
func GreatCircleKm(lat1, lng1, lat2, lng2 float64) float64 {
	const earthKm = 6371.0
	p1, p2 := lat1*math.Pi/180, lat2*math.Pi/180
	dp, dl := (lat2-lat1)*math.Pi/180, (lng2-lng1)*math.Pi/180
	h := math.Pow(math.Sin(dp/2), 2) + math.Cos(p1)*math.Cos(p2)*math.Pow(math.Sin(dl/2), 2)
	return 2 * earthKm * math.Asin(min(math.Sqrt(h), 1))
}

// Weighted is a value and its weight in a mix.
type Weighted[T any] struct {
	Value  T
	Weight int
}

// GlobalAudience is where a worldwide audience lives.
var GlobalAudience = []Weighted[City]{
	{NewYork, 10}, {Toronto, 5}, {Chicago, 8}, {Dallas, 7}, {LosAngeles, 9}, {Seattle, 5},
	{SaoPaulo, 6}, {London, 10}, {Amsterdam, 5}, {Frankfurt, 7}, {Stockholm, 4}, {Warsaw, 4},
	{Johannesburg, 2}, {Mumbai, 4}, {Singapore, 4}, {Tokyo, 4}, {Sydney, 4},
}

// Access is a kind of access link.
type Access int

const (
	Datacenter Access = iota
	Fiber
	Cable
	DSL
	LTE
	Starlink
)

// Accesses lists every kind.
var Accesses = []Access{Datacenter, Fiber, Cable, DSL, LTE, Starlink}

type accessInfo struct {
	name           string
	downMbps       float64
	upMbps         float64
	lastMileMicros int64
}

var accessInfos = [...]accessInfo{
	{"datacenter", 1000, 1000, 500},
	{"fiber", 500, 500, 2_000},
	{"cable", 300, 20, 7_000},
	{"dsl", 50, 10, 10_000},
	{"lte", 30, 8, 25_000},
	{"starlink", 100, 12, 15_000},
}

func (a Access) Name() string   { return accessInfos[a].name }
func (a Access) String() string { return accessInfos[a].name }

// UpMbps is the uplink's rate.
func (a Access) UpMbps() float64 { return accessInfos[a].upMbps }

// DownMbps is the downlink's rate.
func (a Access) DownMbps() float64 { return accessInfos[a].downMbps }

// LastMile is the one-way delay between a host and its city's backbone.
func (a Access) LastMile() time.Duration {
	return time.Duration(accessInfos[a].lastMileMicros) * time.Microsecond
}

// Residential is how residential viewers connect.
var Residential = []Weighted[Access]{{Cable, 40}, {Fiber, 30}, {DSL, 15}, {LTE, 10}, {Starlink, 5}}

// Place is a point on the map as the RTT table sees it: its nearest city
// and its distance from it.
type Place struct {
	Hub    City
	SpurKm float64
}

// spurFactor is a spur's route length over its great-circle distance.
const spurFactor = 1.5

// fiberKmPerMs is how far light in fiber goes in a millisecond.
const fiberKmPerMs = 200.0

// Locate places a point at its nearest city.
func Locate(lat, lng float64) Place {
	best := Place{SpurKm: math.Inf(1)}
	for _, c := range Cities {
		clat, clng := c.Coords()
		if d := GreatCircleKm(lat, lng, clat, clng); d < best.SpurKm {
			best = Place{Hub: c, SpurKm: d}
		}
	}
	return best
}

// At is the place of a city.
func At(c City) Place { return Place{Hub: c} }

// Spur is the round trip between the place and its hub.
func (p Place) Spur() time.Duration {
	return time.Duration(2 * p.SpurKm * spurFactor / fiberKmPerMs * float64(time.Millisecond))
}

// RTT is the round trip between servers at the two places.
func (p Place) RTT(o Place) time.Duration { return p.Hub.RTT(o.Hub) + p.Spur() + o.Spur() }
