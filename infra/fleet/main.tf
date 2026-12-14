locals {
  # The one k3s server. Vint Hill, Virginia. The relays are the fleet
  # controller's buys, booted from relay_user_data (outputs.tf).
  core = { name = "ovh-vin-1", region = "US-EAST-VA-1", machine_type = "d2-4" }

  # Prod's names are the root zone's, every other env's under <env>. The
  # core's live under fleet., where a wildcard answers until they exist
  # (dns.tf).
  base        = var.env == "prod" ? var.zone.name : "${var.env}.${var.zone.name}"
  fleet_zone  = "fleet.${local.base}"
  server_name = "k3s.${local.fleet_zone}"
  relay_zone  = "relay.${local.base}"
  # The in-cluster registry's fixed ClusterIP (k8s/registry.yaml); containerd
  # reaches it over the pod network.
  registry = "10.43.200.200:5000"

  relay_ports = [443]
}

locals {
  ovh_us_project = nonsensitive(var.ovh_us.project_id)
}

resource "random_password" "k3s_token" {
  length  = 48
  special = false
}

# The fleet profile's password, at the home and on every relay.
resource "random_password" "fleet_profile" {
  length  = 32
  special = false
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
    node_name   = ""
    token       = random_password.k3s_token.result
    k3s_version = var.k3s_version
    registry    = local.registry
    tcp_ports   = [22, 6443] # SSH for kubeconfig.sh; relays take none
    node_labels = [
      "strims.gg/role=core",
      "strims.gg/provider=ovh",
      "topology.kubernetes.io/region=${lower(local.core.region)}",
    ]
    node_taints = []
  })
}
