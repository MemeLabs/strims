#!/bin/bash
# Applies the cluster's manifests: apply.sh ENV IMAGE_TAG, in the relay zone
# tofu.sh made, with fleetd's config from tofu and the infra config
# (config.py fleetd-config).
set -euo pipefail
env=${1:?usage: apply.sh ENV IMAGE_TAG}; tag=${2:?usage: apply.sh ENV IMAGE_TAG}
here=$(cd "$(dirname "$0")" && pwd)
out=$("$here/tofu.sh" "$env" output -json)
RELAY_ZONE=$(jq -er .relay_zone.value <<<"$out")
RELAY_ZONE_ID=$(jq -er .relay_zone_id.value <<<"$out")
export KUBECONFIG=${KUBECONFIG:-$HOME/.strims/fleet/$env.kubeconfig}
export RELAY_ZONE RELAY_ZONE_ID IMAGE=10.43.200.200:5000/strims-svc:$tag FLEETD_IMAGE=10.43.200.200:5000/strims-fleetd:$tag
secret=$(python3 "$here/config.py" fleetd-config "$env" <<<"$out")
# A changed config restarts fleetd, which reads it only at start.
FLEETD_CONFIG_HASH=$(sha256sum <<<"$secret" | cut -c1-16)
export FLEETD_CONFIG_HASH
cd "$here/k8s"
kubectl apply -f namespace.yaml -f cert-manager.yaml -f registry.yaml
python3 "$here/config.py" cert-manager-secret | kubectl apply -f -
kubectl apply -f - <<<"$secret"
# The chart's install job ends once cert-manager's API takes certificates
# (its startupapicheck hook).
kubectl -n kube-system wait --for=create --timeout=2m job/helm-install-cert-manager
kubectl -n kube-system wait --for=condition=complete --timeout=10m job/helm-install-cert-manager
for f in certificates.yaml relay.yaml home.yaml fleetd.yaml; do
  envsubst '${RELAY_ZONE} ${RELAY_ZONE_ID} ${IMAGE} ${FLEETD_IMAGE} ${FLEETD_CONFIG_HASH}' < "$f" | kubectl apply -f -
done
