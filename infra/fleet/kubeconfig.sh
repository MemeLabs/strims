#!/bin/bash
# Writes an environment's kubeconfig from its core once k3s is up, with the
# API at its name (tofu's core.api) and everything named strims-ENV:
# kubeconfig.sh ENV, after tofu.sh ENV apply.
set -euo pipefail
env=${1:?usage: kubeconfig.sh ENV}
here=$(cd "$(dirname "$0")" && pwd)
state=${STRIMS_FLEET_STATE:-$HOME/.strims/fleet}
key=${STRIMS_FLEET_SSH_KEY:-$HOME/.ssh/strims-fleet}
core=$("$here/tofu.sh" "$env" output -json core)
ip=$(jq -er .ipv4 <<<"$core"); api=$(jq -er .api <<<"$core")
ssh=(ssh -i "$key" -o StrictHostKeyChecking=accept-new -o "UserKnownHostsFile=$state/known_hosts"
  -o ConnectTimeout=10 -o BatchMode=yes "ubuntu@$ip")

# cloud-init installs k3s a few minutes after boot.
for i in $(seq 60); do
  err=$("${ssh[@]}" sudo test -s /etc/rancher/k3s/k3s.yaml 2>&1) && break
  [ "$i" -lt 60 ] || { echo "kubeconfig.sh: no k3s on $ip after 10 min: $err" >&2; exit 1; }
  sleep 10
done

tmp=$(mktemp "$state/.kubeconfig-XXXXXX")
trap 'rm -f "$tmp"' EXIT
"${ssh[@]}" sudo cat /etc/rancher/k3s/k3s.yaml |
  sed -e "s#https://127.0.0.1:6443#$api#" -e "s/: default\$/: strims-$env/" > "$tmp"
mv "$tmp" "$state/$env.kubeconfig"
echo "$state/$env.kubeconfig"
