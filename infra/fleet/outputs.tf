output "core" {
  value = { name = local.core.name, ipv4 = module.core.ipv4, ipv6 = module.core.ipv6, api = "https://${local.server_name}:6443" }
}

# The user data the fleet controller's buys boot from (production.Boot):
# @NODE_NAME@ is the relay's name, its cluster node's.
output "relay_user_data" {
  sensitive = true
  value = templatefile("${path.module}/cloud-init.yaml.tftpl", {
    role        = "agent"
    server_name = module.core.ipv4
    node_name   = "@NODE_NAME@"
    token       = random_password.k3s_token.result
    k3s_version = var.k3s_version
    registry    = local.registry
    tcp_ports   = local.relay_ports
    node_labels = ["strims.gg/role=relay"]
    node_taints = ["strims.gg/role=relay:NoSchedule"]
  })
}

output "relay_zone" {
  value = aws_route53_zone.relay.name
}

output "relay_zone_id" {
  value = aws_route53_zone.relay.zone_id
}

# What fleetd's config takes (config.py fleetd-config): the fleet's profile,
# whose network has its name, and the key its buys boot with.
output "fleet_profile" {
  value = var.env == "prod" ? "strims" : "strims-${var.env}"
}

output "fleet_password" {
  sensitive = true
  value     = random_password.fleet_profile.result
}

output "operator_ssh_key" {
  value = var.ssh_public_key
}
