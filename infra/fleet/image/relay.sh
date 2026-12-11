#!/bin/bash
# Runs the node's relay. On its first start it makes the relay's profile, a
# network the profile owns, a channel and an RTMP ingress (ingest.sh feeds
# it), kept on the node's volume.
set -euo pipefail
dir=/var/lib/strims
db=$dir/strims.redb
pw=$dir/password
state=$dir/relay.json
host=$NODE_NAME.$RELAY_ZONE
svc() { strims-svc "$@"; }
login=(--db "$db" --profile relay --profile-password-file "$pw")

[ -s "$pw" ] || (umask 077; head -c 32 /dev/urandom | base64 > "$pw")
if [ ! -s "$state" ]; then
  [ -e "$db" ] || svc profiles add --db "$db" --profile relay --profile-password-file "$pw"
  net=$(svc call "${login[@]}" NetworkFrontend.CreateServer '{"name": "dev"}')
  key=$(svc decode strims.type.CertificateBody "$(jq -r .network.certificate.parent.body <<<"$net")" | jq -r .key)
  ch=$(svc call "${login[@]}" VideoChannelFrontend.Create \
    "$(jq -nc --arg k "$key" '{network_key: $k, directory_listing_snippet: {title: "test pattern"}}')")
  svc call "${login[@]}" VideoIngress.SetConfig \
    '{"config": {"enabled": true, "server_addr": "127.0.0.1:1935"}}' > /dev/null
  url=$(svc call "${login[@]}" VideoIngress.GetChannelURL \
    "$(jq -nc --arg id "$(jq -r .channel.id <<<"$ch")" '{id: $id}')" | jq -r .url)
  jq -n --arg key "$key" --arg url "$url" '{network_key: $key, ingest_url: $url}' > "$state.tmp"
  mv "$state.tmp" "$state"
fi
bootstrap=$(jq -r .network_key "$state" | tr '+/' '-_' | tr -d '=')

exec strims-svc "${login[@]}" \
  --api-listen 127.0.0.1:8083 \
  --ws-listen "[::]:443" --ws-tls \
  --hls-listen "[::]:8443" \
  --tls-cert /tls/tls.crt --tls-key /tls/tls.key \
  --public-ip "$HOST_IP" --public-hostname "$host" \
  --bootstrap-network "$bootstrap" --bootstrap-ws-url "wss://$host" \
  "$@"
