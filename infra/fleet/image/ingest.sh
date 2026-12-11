#!/bin/bash
# Publishes a test pattern to the relay's ingress, once relay.sh has made it.
set -euo pipefail
state=/var/lib/strims/relay.json
until [ -s "$state" ]; do sleep 2; done
url=$(jq -r .ingest_url "$state")
while true; do
  ffmpeg -hide_banner -loglevel warning -re \
    -f lavfi -i "testsrc2=size=1280x720:rate=30" -f lavfi -i "sine=frequency=440" \
    -c:v libx264 -preset veryfast -tune zerolatency -g 30 -b:v 2500k -maxrate 2500k -bufsize 5000k \
    -c:a aac -b:a 128k -f flv "$url" || true
  sleep 5
done
