#!/bin/bash
# Runs tofu on an environment's fleet with the operator's credentials from
# ~/.strims/config.yaml, under the zone its fleet.<env>.zone names:
# tofu.sh dev init|plan|apply|... [args].
set -euo pipefail
env=${1:?usage: tofu.sh ENV tofu-args...}; shift
here=$(cd "$(dirname "$0")" && pwd)
state=${STRIMS_FLEET_STATE:-$HOME/.strims/fleet}
mkdir -p -m 700 "$state"
[ -s "$state/$env.passphrase" ] || (umask 077; openssl rand -base64 32 > "$state/$env.passphrase")
key=${STRIMS_FLEET_SSH_KEY:-$HOME/.ssh/strims-fleet}
[ -s "$key" ] || ssh-keygen -q -t ed25519 -N '' -C "strims-fleet" -f "$key"

vars=$(python3 - "$env" <<'PY'
import json, os, shlex, sys, urllib.parse, urllib.request, yaml
c = yaml.safe_load(open(os.path.expanduser("~/.strims/config.yaml")))
env = sys.argv[1]
zone = (c.get("fleet") or {}).get(env, {}).get("zone")
if not zone:
    sys.exit(f"no fleet.{env}.zone in ~/.strims/config.yaml")

# The OVH account's one Public Cloud project.
OVH = {"ovh-us": ("https://auth.us.ovhcloud.com/oauth2/token", "https://api.us.ovhcloud.com/1.0"),
       "ovh-ca": ("https://auth.ca.ovhcloud.com/oauth2/token", "https://api.ca.ovhcloud.com/1.0"),
       "ovh-eu": ("https://auth.eu.ovhcloud.com/oauth2/token", "https://api.eu.ovhcloud.com/1.0")}
def ovh_project(a):
    token_url, api = OVH[a["endpoint"]]
    form = {"grant_type": "client_credentials", "client_id": a["client_id"], "client_secret": a["client_secret"], "scope": "all"}
    with urllib.request.urlopen(urllib.request.Request(token_url, data=urllib.parse.urlencode(form).encode()), timeout=30) as r:
        token = json.load(r)["access_token"]
    with urllib.request.urlopen(urllib.request.Request(api + "/cloud/project", headers={"Authorization": f"Bearer {token}"}), timeout=30) as r:
        (project,) = json.load(r)
    return project
out = {
    "HCLOUD_TOKEN": c["hetzner"]["api_token"],
    "CLOUDFLARE_API_TOKEN": c["cloudflare"]["api_token"],
    "TF_VAR_ovh_us": json.dumps({**{k: c["ovh_us"][k] for k in ("endpoint", "client_id", "client_secret")}, "project_id": ovh_project(c["ovh_us"])}),
    "TF_VAR_zone": json.dumps({"id": c["cloudflare"]["zone_id"], "name": zone}),
}
for k, v in out.items():
    print(f"export {k}={shlex.quote(v)}")
PY
)
eval "$vars"

if [ -z "${STRIMS_OPERATOR_CIDRS:-}" ]; then
  ip=$(curl -sf https://1.1.1.1/cdn-cgi/trace | sed -n 's/^ip=//p')
  STRIMS_OPERATOR_CIDRS="$ip/32"
fi
export TF_VAR_operator_cidrs=$(printf '%s\n' $STRIMS_OPERATOR_CIDRS | jq -Rnc '[inputs]')
export TF_VAR_env=$env
export TF_VAR_ssh_public_key=$(cat "$key.pub")
export TF_ENCRYPTION=$(cat <<HCL
key_provider "pbkdf2" "fleet" {
  passphrase = "$(cat "$state/$env.passphrase")"
}
method "aes_gcm" "fleet" {
  keys = key_provider.pbkdf2.fleet
}
state {
  method   = method.aes_gcm.fleet
  enforced = true
}
plan {
  method   = method.aes_gcm.fleet
  enforced = true
}
HCL
)

cd "$here"
if [ "${1:-}" = init ]; then
  shift
  exec tofu init -backend-config="path=$state/$env.tfstate" "$@"
fi
exec tofu "$@"
