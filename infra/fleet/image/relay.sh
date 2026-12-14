#!/bin/bash
# Runs the node's relay: a strims-svc with no profile until the fleet's
# controller signs it in over its API, served on the node's flannel-wg
# address only. Its links, HLS and bootstrap API share the public 443. Its
# device is named its host name, which marks it a relay's.
set -euo pipefail
# flannel gives flannel-wg its address once the node has joined.
until wg=$(ip -4 -o addr show dev flannel-wg 2>/dev/null | awk '{sub(/\/.*/, "", $4); print $4; exit}') && [ -n "$wg" ]; do
  sleep 2
done

exec strims-svc --db /var/lib/strims/strims.redb --device "$NODE_NAME.$RELAY_ZONE" \
  --server control="$wg:8083" --serve api=control \
  --server public="[::]:443",cert=/tls/tls.crt,key=/tls/tls.key \
  --serve links,hls,bootstrap=public \
  --public-ip "$HOST_IP" --public-hostname "$NODE_NAME.$RELAY_ZONE" \
  --bootstrap-ws-url "wss://$RELAY_ZONE" \
  "$@"
