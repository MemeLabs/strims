variable "env" {
  description = "dev or prod"
  type        = string
  validation {
    condition     = contains(["dev", "prod"], var.env)
    error_message = "env is dev or prod."
  }
}

variable "zone" {
  description = "The Cloudflare zone the fleet's names live under. no_mail gives it records that refuse mail: set by the one env whose config owns them."
  type        = object({ id = string, name = string, no_mail = optional(bool, false) })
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
