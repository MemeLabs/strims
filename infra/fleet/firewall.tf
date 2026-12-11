# Provider firewalls. The hosts run the same rules without the allowlists
# (cloud-init.yaml.tftpl), so a mistake on either side opens nothing.

locals {
  fleet_cidrs = concat([for ip in local.fleet_v4 : "${ip}/32"], [for ip in local.fleet_v6 : "${ip}/128"])
}

resource "hcloud_firewall" "relay" {
  name = "strims-${var.env}-relay"
  apply_to {
    label_selector = "strims-role=relay"
  }
  rule {
    description = "icmp"
    direction   = "in"
    protocol    = "icmp"
    source_ips  = ["0.0.0.0/0", "::/0"]
  }
  rule {
    description = "relay"
    direction   = "in"
    protocol    = "tcp"
    port        = "443"
    source_ips  = ["0.0.0.0/0", "::/0"]
  }
  rule {
    description = "relay https"
    direction   = "in"
    protocol    = "tcp"
    port        = "8443"
    source_ips  = ["0.0.0.0/0", "::/0"]
  }
  rule {
    description = "wireguard"
    direction   = "in"
    protocol    = "udp"
    port        = "51820-51821"
    source_ips  = local.fleet_cidrs
  }
  rule {
    description = "ssh"
    direction   = "in"
    protocol    = "tcp"
    port        = "22"
    source_ips  = var.operator_cidrs
  }
}

# The core server has no provider firewall yet: OVH refuses security group
# changes on the project until support lifts its outgoing-SMTP restriction.
# Its host firewall admits 6443 from anywhere meanwhile.
