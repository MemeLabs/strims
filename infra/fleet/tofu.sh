#!/bin/bash
# Runs tofu on an environment's fleet with the operator's credentials from
# the infra config (config.py), under its dns.root_zone:
# tofu.sh dev init|plan|apply|... [args].
set -euo pipefail
env=${1:?usage: tofu.sh ENV tofu-args...}; shift
here=$(cd "$(dirname "$0")" && pwd)
state=${STRIMS_FLEET_STATE:-$HOME/.strims/fleet}
mkdir -p -m 700 "$state"
[ -s "$state/$env.passphrase" ] || (umask 077; openssl rand -base64 32 > "$state/$env.passphrase")
key=${STRIMS_FLEET_SSH_KEY:-$HOME/.ssh/strims-fleet}
[ -s "$key" ] || ssh-keygen -q -t ed25519 -N '' -C "strims-fleet" -f "$key"

vars=$(python3 "$here/config.py" tofu-env)
unset AWS_PROFILE AWS_SESSION_TOKEN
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
