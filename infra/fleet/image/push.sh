#!/bin/bash
# Builds the fleet's images on the host and pushes them to its registry,
# which it applies first as apply.sh does: push.sh ENV TAG, before apply.sh
# ENV TAG.
set -euo pipefail
env=${1:?usage: push.sh ENV TAG}; tag=${2:?usage: push.sh ENV TAG}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
export KUBECONFIG=${KUBECONFIG:-$HOME/.strims/fleet/$env.kubeconfig}

ctx=$(mktemp -d)
pf=
trap 'rm -rf "$ctx"; [ -z "$pf" ] || kill "$pf" 2>/dev/null || true' EXIT
mkdir "$ctx/svc" "$ctx/fleetd"

# The registry comes up while the images build.
kubectl apply -f "$here/../k8s/namespace.yaml" -f "$here/../k8s/registry.yaml"

(cd "$root" && cargo build --release -p strims-svc)
cp "$root/target/release/strims-svc" "$here/relay.sh" "$here/Dockerfile" "$ctx/svc/"
(cd "$root" && CGO_ENABLED=0 go build -trimpath -o "$ctx/fleetd/fleetd" ./infra/cmd/fleetd)
cp "$("$root/hack/highs/install.sh")" "$ctx/fleetd/highs"
cp "$here/fleetd.Dockerfile" "$ctx/fleetd/Dockerfile"

docker build -t "localhost:5000/strims-svc:$tag" "$ctx/svc"
docker build -t "localhost:5000/strims-fleetd:$tag" "$ctx/fleetd"

kubectl -n strims rollout status deploy/registry --timeout=5m
kubectl -n strims port-forward svc/registry 5000:5000 >/dev/null &
pf=$!
for i in $(seq 30); do
  curl -sf http://localhost:5000/v2/ >/dev/null && break
  kill -0 "$pf" 2>/dev/null && [ "$i" -lt 30 ] || { echo "push.sh: the registry doesn't answer" >&2; exit 1; }
  sleep 1
done
docker push "localhost:5000/strims-svc:$tag"
docker push "localhost:5000/strims-fleetd:$tag"
