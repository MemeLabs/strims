variable "env" {
  description = "dev or prod"
  type        = string
}

variable "zone" {
  description = "The Cloudflare zone the fleet's names live under."
  type        = object({ id = string, name = string })
}

variable "ovh_us" {
  type      = object({ endpoint = string, client_id = string, client_secret = string, project_id = string })
  sensitive = true
}

variable "operator_cidrs" {
  description = "Addresses allowed to SSH to nodes and reach the k3s API."
  type        = list(string)
}

variable "ssh_public_key" {
  type = string
}

variable "k3s_version" {
  type    = string
  default = "v1.37.3+k3s1"
}
