// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package oci

// family is a flex VM shape's prices and CPUs.
type family struct {
	// ocpuSKU and memorySKU are its price list part numbers, per OCPU-hour
	// and GB-hour.
	ocpuSKU, memorySKU string
	// vcpus is the vCPUs of an OCPU: an x86 core's two threads, an Ampere
	// Altra core, or two AmpereOne cores.
	vcpus int
	arch  string
	// freeOCPUHours is the OCPU-hours a month the account gets free in its
	// home region (Oracle's Always Free resources page: "the first 1,500
	// OCPU hours and 9,000 GB hours per month"; the price list's free tier
	// still shows the 3,000 of before).
	freeOCPUHours float64
}

// families are the flex shapes the market sells.
var families = map[string]family{
	"VM.Standard.E3.Flex": {ocpuSKU: "B92306", memorySKU: "B92307", vcpus: 2, arch: "amd64"},
	"VM.Standard.E4.Flex": {ocpuSKU: "B93113", memorySKU: "B93114", vcpus: 2, arch: "amd64"},
	"VM.Standard.E5.Flex": {ocpuSKU: "B97384", memorySKU: "B97385", vcpus: 2, arch: "amd64"},
	"VM.Standard.E6.Flex": {ocpuSKU: "B111129", memorySKU: "B111130", vcpus: 2, arch: "amd64"},
	"VM.Standard3.Flex":   {ocpuSKU: "B94176", memorySKU: "B94177", vcpus: 2, arch: "amd64"},
	"VM.Standard.A1.Flex": {ocpuSKU: "B93297", memorySKU: "B93298", vcpus: 1, arch: "arm64", freeOCPUHours: 1500},
	"VM.Standard.A2.Flex": {ocpuSKU: "B109529", memorySKU: "B109530", vcpus: 2, arch: "arm64"},
	"VM.Standard.A4.Flex": {ocpuSKU: "B112145", memorySKU: "B112146", vcpus: 2, arch: "arm64"},
}

// Price list part numbers of a node's boot volume, per GB-month.
const (
	bootStorageSKU = "B91961"
	bootVPUSKU     = "B91962"
)

// Outbound data transfer's part numbers, per GB a month, by where it
// originates.
const (
	egressNAEU   = "B88327" // North America, Europe and UK
	egressAPACSA = "B93455" // APAC, Japan and South America
	egressMEA    = "B93456" // Middle East and Africa
)

// site is a region's place and egress price.
type site struct {
	country, city string
	lat, lng      float64
	egressSKU     string
}

// sites are the commercial regions.
var sites = map[string]site{
	"us-ashburn-1":      {"US", "Ashburn, VA", 39.05, -77.49, egressNAEU},
	"us-phoenix-1":      {"US", "Phoenix, AZ", 33.45, -112.07, egressNAEU},
	"us-sanjose-1":      {"US", "San Jose, CA", 37.34, -121.89, egressNAEU},
	"us-chicago-1":      {"US", "Chicago, IL", 41.88, -87.63, egressNAEU},
	"ca-toronto-1":      {"CA", "Toronto", 43.65, -79.38, egressNAEU},
	"ca-montreal-1":     {"CA", "Montreal", 45.50, -73.57, egressNAEU},
	"mx-queretaro-1":    {"MX", "Querétaro", 20.59, -100.39, egressNAEU},
	"mx-monterrey-1":    {"MX", "Monterrey", 25.69, -100.32, egressNAEU},
	"uk-london-1":       {"GB", "London", 51.51, -0.13, egressNAEU},
	"uk-cardiff-1":      {"GB", "Newport", 51.59, -2.99, egressNAEU},
	"eu-frankfurt-1":    {"DE", "Frankfurt", 50.11, 8.68, egressNAEU},
	"eu-amsterdam-1":    {"NL", "Amsterdam", 52.37, 4.90, egressNAEU},
	"eu-zurich-1":       {"CH", "Zurich", 47.38, 8.54, egressNAEU},
	"eu-paris-1":        {"FR", "Paris", 48.86, 2.35, egressNAEU},
	"eu-marseille-1":    {"FR", "Marseille", 43.30, 5.37, egressNAEU},
	"eu-milan-1":        {"IT", "Milan", 45.46, 9.19, egressNAEU},
	"eu-stockholm-1":    {"SE", "Stockholm", 59.33, 18.07, egressNAEU},
	"eu-madrid-1":       {"ES", "Madrid", 40.42, -3.70, egressNAEU},
	"eu-jovanovac-1":    {"RS", "Jovanovac", 44.02, 20.91, egressNAEU},
	"sa-saopaulo-1":     {"BR", "São Paulo", -23.55, -46.63, egressAPACSA},
	"sa-vinhedo-1":      {"BR", "Vinhedo", -23.03, -46.98, egressAPACSA},
	"sa-santiago-1":     {"CL", "Santiago", -33.45, -70.67, egressAPACSA},
	"sa-valparaiso-1":   {"CL", "Valparaíso", -33.05, -71.62, egressAPACSA},
	"sa-bogota-1":       {"CO", "Bogotá", 4.71, -74.07, egressAPACSA},
	"ap-tokyo-1":        {"JP", "Tokyo", 35.68, 139.69, egressAPACSA},
	"ap-osaka-1":        {"JP", "Osaka", 34.69, 135.50, egressAPACSA},
	"ap-seoul-1":        {"KR", "Seoul", 37.57, 126.98, egressAPACSA},
	"ap-chuncheon-1":    {"KR", "Chuncheon", 37.88, 127.73, egressAPACSA},
	"ap-mumbai-1":       {"IN", "Mumbai", 19.08, 72.88, egressAPACSA},
	"ap-hyderabad-1":    {"IN", "Hyderabad", 17.39, 78.49, egressAPACSA},
	"ap-singapore-1":    {"SG", "Singapore", 1.35, 103.82, egressAPACSA},
	"ap-singapore-2":    {"SG", "Singapore", 1.35, 103.82, egressAPACSA},
	"ap-batam-1":        {"ID", "Batam", 1.13, 104.05, egressAPACSA},
	"ap-sydney-1":       {"AU", "Sydney", -33.87, 151.21, egressAPACSA},
	"ap-melbourne-1":    {"AU", "Melbourne", -37.81, 144.96, egressAPACSA},
	"il-jerusalem-1":    {"IL", "Jerusalem", 31.77, 35.21, egressMEA},
	"me-jeddah-1":       {"SA", "Jeddah", 21.49, 39.19, egressMEA},
	"me-riyadh-1":       {"SA", "Riyadh", 24.71, 46.68, egressMEA},
	"me-dubai-1":        {"AE", "Dubai", 25.20, 55.27, egressMEA},
	"me-abudhabi-1":     {"AE", "Abu Dhabi", 24.45, 54.38, egressMEA},
	"af-johannesburg-1": {"ZA", "Johannesburg", -26.20, 28.05, egressMEA},
}
