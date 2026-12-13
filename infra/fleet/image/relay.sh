#!/bin/bash
# Runs the node's relay: a strims-svc with no profile until the fleet's
# controller signs it in over its API, which listens on the node's
# flannel-wg address only. Its device is named its host name, which marks
# it a relay's.
set -euo pipefail
# flannel gives flannel-wg its address once the node has joined.
until wg=$(ip -4 -o addr show dev flannel-wg 2>/dev/null | awk '{sub(/\/.*/, "", $4); print $4; exit}') && [ -n "$wg" ]; do
  sleep 2
done

exec strims-svc --db /var/lib/strims/strims.redb --device "$NODE_NAME.$RELAY_ZONE" \
  --api-listen "$wg:8083" \
  --ws-listen "[::]:443" --ws-tls \
  --hls-listen "[::]:8443" \
  --tls-cert /tls/tls.crt --tls-key /tls/tls.key \
  --public-ip "$HOST_IP" --public-hostname "$NODE_NAME.$RELAY_ZONE" \
  --bootstrap-ws-url "wss://$RELAY_ZONE" \
  "$@"
