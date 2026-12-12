output "core" {
  value = { name = local.core.name, ipv4 = module.core.ipv4, ipv6 = module.core.ipv6, api = "https://${local.server_name}:6443" }
}

output "relays" {
  value = { for k, r in local.relay_ips : k => { ipv4 = r.ipv4, ipv6 = r.ipv6, name = "${k}.${local.relay_zone}" } }
}

output "relay_zone_id" {
  value = aws_route53_zone.relay.zone_id
}
