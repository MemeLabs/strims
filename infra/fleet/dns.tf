# Core names get an A record only: viewers never reach them, and Cloudflare's
# free plan caps a zone's records.
resource "cloudflare_dns_record" "k3s" {
  zone_id = var.zone.id
  name    = local.server_name
  type    = "A"
  content = module.core.ipv4
  ttl     = 300
  proxied = false
}

# A node that looks a core name up before its record exists would cache the
# miss for the zone's negative TTL (30 min); the wildcard answers instead, an
# unroutable address cached for a minute. It answers A lookups only: a name
# with its own A record answers AAAA lookups with no data, wildcard or not.
resource "cloudflare_dns_record" "fleet_wildcard" {
  zone_id = var.zone.id
  name    = "*.${local.fleet_zone}"
  type    = "A"
  content = "192.0.2.1"
  ttl     = 60
  proxied = false
}

# Relays get A and AAAA, for IPv6 viewers on WebSocket links.
resource "cloudflare_dns_record" "relay" {
  for_each = merge([for k, r in local.relay_ips : { "${k}/A" = { name = k, type = "A", ip = r.ipv4 }, "${k}/AAAA" = { name = k, type = "AAAA", ip = r.ipv6 } }]...)
  zone_id  = var.zone.id
  name     = "${each.value.name}.${local.relay_zone}"
  type     = each.value.type
  content  = each.value.ip
  ttl      = 300
  proxied  = false
}

# The dev zone sends and receives no mail.
resource "cloudflare_dns_record" "no_mail" {
  for_each = var.env == "dev" ? {
    spf   = { name = var.zone.name, type = "TXT", content = "\"v=spf1 -all\"", priority = null }
    dmarc = { name = "_dmarc.${var.zone.name}", type = "TXT", content = "\"v=DMARC1; p=reject\"", priority = null }
    mx    = { name = var.zone.name, type = "MX", content = ".", priority = 0 }
  } : {}
  zone_id  = var.zone.id
  name     = each.value.name
  type     = each.value.type
  content  = each.value.content
  priority = each.value.priority
  ttl      = 3600
}
