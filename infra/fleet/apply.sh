#!/bin/bash
# Applies the cluster's manifests: apply.sh ENV IMAGE_TAG, under the infra
# config's dns.root_zone (config.py) and the relay zone tofu.sh made.
set -euo pipefail
env=${1:?usage: apply.sh ENV IMAGE_TAG}; tag=${2:?usage: apply.sh ENV IMAGE_TAG}
here=$(cd "$(dirname "$0")" && pwd)
zone=$(python3 "$here/config.py" zone)
zone_id=$("$here/tofu.sh" "$env" output -raw relay_zone_id)
export KUBECONFIG=${KUBECONFIG:-$HOME/.strims/fleet/$env.kubeconfig}
export RELAY_ZONE=relay.$zone RELAY_ZONE_ID=$zone_id IMAGE=10.43.200.200:5000/strims-svc:$tag
cd "$here/k8s"
kubectl apply -f namespace.yaml -f cert-manager.yaml -f registry.yaml
python3 "$here/config.py" cert-manager-secret | kubectl apply -f -
# The chart's install job ends once cert-manager's API takes certificates
# (its startupapicheck hook).
kubectl -n kube-system wait --for=create --timeout=2m job/helm-install-cert-manager
kubectl -n kube-system wait --for=condition=complete --timeout=10m job/helm-install-cert-manager
for f in certificates.yaml relay.yaml home.yaml; do
  envsubst '${RELAY_ZONE} ${RELAY_ZONE_ID} ${IMAGE}' < "$f" | kubectl apply -f -
done
