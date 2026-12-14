# Device lab

A page that real devices on the LAN keep open, and a loopback controller
that runs code on them: for playback, capture and HLS checks on an iPhone,
or on Chrome and Firefox on another machine.

```
hack/lab/mkcert.sh LAN_IP              # once: the lab CA and the server's certificate
node hack/lab/server.mjs LAN_IP        # the dev machine's LAN address
```

- http://LAN_IP:8080/ serves the lab CA. Install and trust it once on
  each device; on iOS, install the profile, then turn on full trust under
  Settings > General > About > Certificate Trust Settings. The CA is
  name-constrained to that one address, so its key vouches for no other
  host. `mkcert.sh` keeps an existing CA and makes only a new server
  certificate, so devices keep trusting it.
- https://LAN_IP:8443/ is the agent page. Tap "Unlock" (it starts
  `window.labAudio`, and plays `window.labSpareVideo` unmuted so probes may
  play sound later without a tap) and "Tap to keep the screen awake". The
  page never reloads itself: a reload loses the tap.
- http://127.0.0.1:8090/ is the controller, on loopback only:
  `GET /clients`, `POST /eval?client=ID&timeout=MS` (the body runs as an
  async function body on the device, and its JSON-safe value comes back),
  `GET /log?n=N`.

A strims-svc on the LAN serves the UI's API and its node's links on one
`wss://` server with the lab's certificate, so the devices' browsers link to
it directly:

```
strims-svc --db ./strims.redb --api-path /manage \
  --server lab=0.0.0.0:8083,cert=hack/lab/tls/server.crt,key=hack/lab/tls/server.key \
  --serve api,links=lab
```

Adding `hls,bootstrap` to `--serve`, with `--bootstrap-ws-url
wss://LAN_IP:8083`, puts HLS (HTTP/2) and the watch page's bootstrap API on
the same port. Signing in logs the node's bootstrap URL,
`node started ... ws_uri="wss://LAN_IP:8083/<profile key>"`. Native nodes bootstrapping to
it pass `--tls-ca hack/lab/tls/ca.crt`.

`tls/` and the server's `events.jsonl` stay out of git (`.gitignore`).
