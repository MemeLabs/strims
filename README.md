<br />
<div align="center">
  <img src=".github/gopher.png" align="right"
       alt="A cute gopher eating popcorn" width="200" height="275">
  <h1>strims</h1>
  <small>distributed live streaming</small>
</div>
<br />

[setup](#setup)

[web ui](#web-ui)

[headless service](#headless-service)

[streaming](#streaming)

[connecting remote peers](#connecting-remote-peers)

[checks](#checks)

The node is written in Rust (`crates/`). It runs natively as `strims-svc` and
in the browser as `strims-wasm`. `crates/PLAN.md` lists the remaining work and
`crates/CONVENTIONS.md` the rules for working on it. `infra/` holds the
deployment tooling, which is written in Go.

## setup

1. Install rustup. `rust-toolchain.toml` picks the toolchain, its components
   and the `wasm32-unknown-unknown` target.

1. Install `wasm-bindgen-cli` at strims-wasm's `wasm-bindgen` pin:

   ```sh
   $ cargo install wasm-bindgen-cli --version 0.2.130 --locked
   ```

1. Install node.js, pnpm at package.json's `packageManager` version, and
   the ui's dependencies:

   ```sh
   $ npm install -g pnpm@10.34.9
   $ pnpm install --frozen-lockfile
   ```

1. Generate a self signed root certificate using the instructions in
   [/hack/tls](/hack/tls)

## web ui

1. Run the webpack dev server. Its strims-wasm loader builds the browser node
   with cargo and wasm-bindgen.

   ```sh
   $ pnpm run dev:web
   ```

   > _on Windows depending on the directory permissions this may throw an error, if
   this happens execute the command from the error message then retry the run command._

   ```
   Error: Command failed: git rev-parse HEAD ...
   ```

   ```sh
   $ git config --global --add safe.directory /workspaces/strims
   ```

1. In the web ui at `https://<dev machine IP>:8080` click `new login` and sign
   up. The profile's node runs in a worker in the page.

## linux app

`apps/linux` is a native GTK 4 app with the node in its process. On Ubuntu
26.04 it builds with `build-essential pkg-config libgtk-4-dev libadwaita-1-dev
libwebkitgtk-6.0-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev` and
plays streams with
`gstreamer1.0-gtk4 gstreamer1.0-plugins-good gstreamer1.0-libav`:

```sh
$ cd apps/linux
$ cargo run --release              # the app
$ cargo run --bin strims-storybook # its views on fixed data
$ hack/install.sh                  # into ~/.local, with a desktop entry
```

`hack/dev.sh` runs a command in a container that has all of this and a
virtual display, such as the tests: `hack/dev.sh cargo test`.
`hack/visual.py --compare main` shoots the storybook in `main`'s build and
this checkout's, and reports the pictures that differ under
`target/storybook/linux/compare/`.

## headless service

1. Run `strims-svc`. It keeps its profiles in one redb file and runs one
   profile's node at a time. `--help` lists its options.

   ```sh
   $ cargo run --release -p strims-svc -- --db ./strims.redb --api-path /manage \
       --server dev=127.0.0.1:8083 --serve api,links=dev --allow-insecure-ws
   ```

   `--server` defines an HTTP server and `--serve` puts services on it: here
   the API and its node's WebSocket links share one. The webpack dev server
   proxies `wss://<dev machine IP>:8080/manage` and
   `wss://<dev machine IP>:8080/<hex key>` to it.

1. In the web ui click `new login`, toggle the `advanced` options, enter
   `wss://<dev machine IP>:8080/manage` and sign up. The profile's node runs in
   the service.

## streaming

1. Create a network

1. In video ingress, toggle `enable` and click `save changes`

1. Click `channels` at the bottom of the ingress form

1. Enter a title for your stream, select your network from the dropdown, and
   click `create channel`.

   > _on Windows, the RTMP address for this channel ingress should be `rtmp://0.0.0.0:1935/live`_

1. In the channels table click the menu icon to the right of the ingress url and
   click `copy stream key`

1. In OBS stream settings, choose `Custom...` from the service dropdown. Enter
  `rtmp://0.0.0.0:1935/live` for the server and paste the stream key you copied
  from the channel list.

   > _on Windows, this address should be `rtmp://127.0.0.1:1935/live`_

1. In OBS output settings set the keyframe interval to 1 and the bitrate to
   6000kbps

1. Close OBS settings and click `start streaming`

1. Click the strims icon to exit settings and click the network gem in the left
   nav. click the stream thumbnail in the network directory to watch the stream.

This stream is looped back through the headless service's frontend api. Continue
to connect a remote peer and watch the stream via p2p.

### subtitles and captions

- **Subtitles.** ffmpeg leaves an input's subtitle streams (SRT, ASS,
  mov_text) out of FLV and RTMP output unless you map one and encode it as
  text: `-map 0:v -map 0:a -map 0:s:0 -c:s text`. Each cue then arrives as
  `onTextData`, without its styling or end time; the node estimates how long
  it shows.
- **Closed captions** (CEA-608 in the video) reach the node only if your
  encoder keeps them: libx264 does by default at an unchanged frame rate,
  libx265 only with `-a53cc 1`. Changing the frame rate in your ffmpeg
  garbles or drops them. The node's own renditions keep them at any rate.
- ffmpeg doesn't turn captions into `onTextData` subtitles, or the reverse.

## connecting remote peers

1. In the web ui while logged into your headless service open the networks
   list in settings.

1. In the networks table click the menu icon to the right of the certificate
   expiry and choose `create invite`.

1. In the invite form click `create invite`

1. Create or log into a browser profile in the web ui.

1. From the `add network` menu in the networks list in settings choose `add
   invite code`, paste the invite code, and click `join network`

1. In bootstrap settings create a bootstrap client for the headless service's
   node, `wss://<dev machine IP>:8080/<hex key>`, where `<hex key>` is the
   headless profile's public key in hex

1. Find the stream thumbnail in the network directory

## command line

`strims-svc`'s commands do what the web ui does, from a shell: `call` calls
any method of the frontend API the ui calls (`methods` lists them, `describe`
shows their messages), and `profiles` lists, adds, removes, exports and
imports a store's profiles. Requests and responses are JSON (`bytes` in
base64, 64-bit integers as strings); `decode` and `encode` turn a message
carried in a `bytes` field to JSON and back. `strims-svc call --help` has the
details.

A call runs on a store no service holds (`--db`), starting the profile's node
for the call, or over a running service's API (`--api`, by default
`ws://127.0.0.1:8083/api`):

```sh
$ alias svc='cargo run -q -p strims-svc --'
$ printf %s '<password>' > ./pw
$ svc profiles add --db ./strims.redb --profile alice --profile-password-file ./pw
$ LOGIN='--db ./strims.redb --profile alice --profile-password-file ./pw'
$ svc call $LOGIN NetworkFrontend.CreateServer '{"name": "streams"}' > network.json
$ # the network's key is its root certificate's
$ svc decode strims.type.CertificateBody "$(jq -r .network.certificate.parent.body network.json)"
$ svc call $LOGIN NetworkFrontend.CreateInvitation '{"network_id": "<id>"}'
$ svc call $LOGIN VideoChannelFrontend.Create \
    '{"network_key": "<key>", "directory_listing_snippet": {"title": "live"}}'
$ svc call $LOGIN VideoIngress.SetConfig \
    '{"config": {"enabled": true, "server_addr": "127.0.0.1:1935"}}'
$ svc call $LOGIN VideoIngress.GetChannelURL '{"id": "<channel id>"}'
$ svc call --api ws://127.0.0.1:8083/manage --profile alice \
    --profile-password-file ./pw --limit 1 DirectoryFrontend.WatchListings
```

`profiles export` writes a profile and its store, still sealed, to a file
that `profiles import` adds to another store: a backup or a move, since the
import is the same device. A second device of a profile pairs: call
`ReplicationFrontend.CreatePairingToken`, then `AuthFrontend.SignIn` with
the token where the new device's store is.

## one-click watch page

The watch page lists a network's streams and plays one in a click, without a
profile set up first: the page's node makes a profile of its own and joins the
network from an invitation the headless service vends. The service serves this
for networks its profile owns, over the bootstrap API
(`/api/v1/directory/events`, `/api/v1/directory/thumbnails/...`,
`/api/v1/invitation/<network key>`).

1. Sign up on the headless service and create a network, as above. The
   network's key is in the web ui's directory URL, `/directory/<network key>`.

1. Stop the service, put the profile's password in a file, and run it again
   with the profile signed in at start and the bootstrap API on:

   ```sh
   $ printf %s '<password>' > ./owner.password
   $ cargo run --release -p strims-svc -- --db ./strims.redb --api-path /manage \
       --server dev=127.0.0.1:8083 --serve api,links,hls,bootstrap=dev \
       --allow-insecure-ws \
       --profile <name> --profile-password-file ./owner.password \
       --bootstrap-network <network key> \
       --bootstrap-ws-url wss://<dev machine IP>:8080
   ```

   The webpack dev server proxies `https://<dev machine IP>:8080/api/v1` to
   the same server. The invitations' bootstrap client dials
   `--bootstrap-ws-url` and the profile's key, the URL the dev server proxies
   to the node's links: a browser dials only `wss://`.

1. Open `https://<dev machine IP>:8080/watch` and click a stream.

Outside the dev server, serve the links, HLS and the bootstrap API on one
server with a certificate (`--server public=[::]:443,cert=<path>,key=<path>
--serve links,hls,bootstrap=public`), for a `wss://` `--bootstrap-ws-url`,
and keep the API on a server only its operator reaches: whoever reaches it
can sign up and run the node. The page (`watch.html` in `dist/web`, served
for `/watch` and every path under it) asks the API on its own origin; one
served from another origin is built with `WATCH_API_URL=https://<the public
server's host:port> pnpm exec webpack --mode production`. Every invitation the API
vends is the owner's, and the owner's invitations admit any number of
newcomers until they expire.

## checks

`crates/CONVENTIONS.md` lists the checks to run from the repo root before
committing: formatting, clippy, the workspace's tests, the wasm build, and
strims-wasm's browser suites.
