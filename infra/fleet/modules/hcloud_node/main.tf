terraform {
  required_providers {
    hcloud = { source = "hetznercloud/hcloud" }
  }
}

variable "name" { type = string }
variable "region" { type = string }
variable "machine_type" { type = string }
variable "user_data" { type = string }
variable "ssh_key_ids" { type = list(string) }
variable "labels" { type = map(string) }

resource "hcloud_server" "this" {
  name        = var.name
  location    = var.region
  server_type = var.machine_type
  image       = "ubuntu-24.04"
  ssh_keys    = var.ssh_key_ids
  user_data   = var.user_data
  labels      = var.labels
  public_net {
    ipv4_enabled = true
    ipv6_enabled = true
  }
  lifecycle {
    # A changed template applies to new nodes; replace a node to roll it.
    ignore_changes = [user_data, image]
  }
}

output "ipv4" { value = hcloud_server.this.ipv4_address }
output "ipv6" { value = hcloud_server.this.ipv6_address }
