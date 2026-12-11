#!/bin/bash
# Applies the cluster's manifests: apply.sh ENV IMAGE_TAG, under the zone
# ~/.strims/config.yaml's fleet.<env>.zone names.
set -euo pipefail
env=${1:?usage: apply.sh ENV IMAGE_TAG}; tag=${2:?usage: apply.sh ENV IMAGE_TAG}
zone=$(python3 - "$env" <<'PY'
import os, sys, yaml
c = yaml.safe_load(open(os.path.expanduser("~/.strims/config.yaml")))
zone = (c.get("fleet") or {}).get(sys.argv[1], {}).get("zone")
if not zone:
    sys.exit(f"no fleet.{sys.argv[1]}.zone in ~/.strims/config.yaml")
print(zone)
PY
)
export KUBECONFIG=${KUBECONFIG:-$HOME/.strims/fleet/$env.kubeconfig}
export RELAY_ZONE=relay.$zone IMAGE=10.43.200.200:5000/strims-svc:$tag
cd "$(dirname "$0")/k8s"
kubectl apply -f namespace.yaml -f registry.yaml
for f in certificates.yaml relay.yaml; do
  envsubst '${RELAY_ZONE} ${IMAGE}' < "$f" | kubectl apply -f -
done
