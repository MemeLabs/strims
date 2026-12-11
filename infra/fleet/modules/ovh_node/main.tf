terraform {
  required_providers {
    ovh = { source = "ovh/ovh" }
  }
}

variable "project_id" { type = string }
variable "name" { type = string }
variable "region" { type = string }
variable "machine_type" { type = string }
variable "user_data" { type = string }
variable "ssh_key_name" { type = string }

data "ovh_cloud_project_flavors" "this" {
  service_name = var.project_id
  region       = var.region
  name_filter  = var.machine_type
}

data "ovh_cloud_project_images" "this" {
  service_name = var.project_id
  region       = var.region
  os_type      = "linux"
}

locals {
  flavor = one([for f in data.ovh_cloud_project_flavors.this.flavors : f.id if f.name == var.machine_type && f.os_type == "linux"])
  image  = one([for i in data.ovh_cloud_project_images.this.images : i.id if i.name == "Ubuntu 24.04"])
}

# The v1 instance: the v2 one takes security groups, which OVH refuses to
# change on a project until support lifts its outgoing-SMTP restriction.
resource "ovh_cloud_project_instance" "this" {
  service_name   = var.project_id
  region         = var.region
  name           = var.name
  billing_period = "hourly"
  user_data      = var.user_data
  flavor {
    flavor_id = local.flavor
  }
  boot_from {
    image_id = local.image
  }
  ssh_key {
    name = var.ssh_key_name
  }
  network {
    public = true
  }
  lifecycle {
    ignore_changes = [user_data, boot_from]
  }
}

locals {
  addresses = ovh_cloud_project_instance.this.addresses
}

output "ipv4" { value = one([for a in local.addresses : a.ip if a.version == 4]) }
output "ipv6" { value = one([for a in local.addresses : a.ip if a.version == 6]) }
