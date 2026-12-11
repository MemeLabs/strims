locals {
  # The one k3s server. Vint Hill, Virginia.
  core = { name = "ovh-vin-1", region = "US-EAST-VA-1", machine_type = "d2-4" }

  # The relays: adding a line adds a relay, removing it deletes the VM.
  relays = {
    "hz-fsn-1" = { provider = "hcloud", region = "fsn1", machine_type = "cx23", egress_mbps = 200, egress_kpps = 20 }
  }

  # The core's names live under fleet., where a wildcard answers until
  # they exist (dns.tf).
  fleet_zone  = "fleet.${var.zone.name}"
  server_name = "k3s.${local.fleet_zone}"
  relay_zone  = "relay.${var.zone.name}"
  # The in-cluster registry's fixed ClusterIP (k8s/registry.yaml); containerd
  # reaches it over the pod network.
  registry = "10.43.200.200:5000"

  relay_ports = [443, 8443]
}

locals {
  ovh_us_project = nonsensitive(var.ovh_us.project_id)
}

resource "random_password" "k3s_token" {
  length  = 48
  special = false
}

resource "hcloud_ssh_key" "operator" {
  name       = "strims-${var.env}"
  public_key = var.ssh_public_key
}

resource "ovh_cloud_project_ssh_key" "operator" {
  provider     = ovh.us
  service_name = local.ovh_us_project
  name         = "strims-${var.env}"
  public_key   = var.ssh_public_key
}

module "core" {
  source    = "./modules/ovh_node"
  providers = { ovh = ovh.us }

  project_id   = local.ovh_us_project
  name         = local.core.name
  region       = local.core.region
  machine_type = local.core.machine_type
  ssh_key_name = ovh_cloud_project_ssh_key.operator.name
  user_data = templatefile("${path.module}/cloud-init.yaml.tftpl", {
    role        = "server"
    server_name = local.server_name
    token       = random_password.k3s_token.result
    k3s_version = var.k3s_version
    registry    = local.registry
    tcp_ports   = [6443]
    node_labels = [
      "strims.gg/role=core",
      "strims.gg/provider=ovh",
      "topology.kubernetes.io/region=${lower(local.core.region)}",
    ]
    node_taints = []
  })
}

module "relay_hcloud" {
  source   = "./modules/hcloud_node"
  for_each = { for k, v in local.relays : k => v if v.provider == "hcloud" }

  name         = each.key
  region       = each.value.region
  machine_type = each.value.machine_type
  ssh_key_ids  = [hcloud_ssh_key.operator.id]
  labels       = { "strims-role" = "relay" }
  user_data = templatefile("${path.module}/cloud-init.yaml.tftpl", {
    role        = "agent"
    server_name = module.core.ipv4
    token       = random_password.k3s_token.result
    k3s_version = var.k3s_version
    registry    = local.registry
    tcp_ports   = local.relay_ports
    node_labels = [
      "strims.gg/role=relay",
      "strims.gg/provider=hetzner",
      "strims.gg/dns-name=${each.key}.${local.relay_zone}",
      "strims.gg/egress-mbps=${each.value.egress_mbps}",
      "strims.gg/egress-kpps=${each.value.egress_kpps}",
      "topology.kubernetes.io/region=${each.value.region}",
    ]
    node_taints = ["strims.gg/role=relay:NoSchedule"]
  })
}

locals {
  relay_ips = merge(module.relay_hcloud)
  fleet_v4  = concat([module.core.ipv4], [for r in local.relay_ips : r.ipv4])
  fleet_v6  = concat([module.core.ipv6], [for r in local.relay_ips : r.ipv6])
}
