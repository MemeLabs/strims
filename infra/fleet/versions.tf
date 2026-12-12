terraform {
  required_version = ">= 1.10"
  required_providers {
    hcloud     = { source = "hetznercloud/hcloud", version = "~> 1.71" }
    ovh        = { source = "ovh/ovh", version = "~> 2.27" }
    cloudflare = { source = "cloudflare/cloudflare", version = "~> 5.30" }
    aws        = { source = "hashicorp/aws", version = "~> 6.75" }
    random     = { source = "hashicorp/random", version = "~> 3.9" }
  }
  # tofu.sh sets the local state path and the state encryption key.
  backend "local" {}
}

provider "hcloud" {}
provider "cloudflare" {}

# Route53, whose API lives in us-east-1.
provider "aws" {
  region = "us-east-1"
}

provider "ovh" {
  alias         = "us"
  endpoint      = var.ovh_us.endpoint
  client_id     = var.ovh_us.client_id
  client_secret = var.ovh_us.client_secret
}
