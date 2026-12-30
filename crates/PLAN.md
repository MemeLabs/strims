# Plan

Forward-looking work only. What exists is described by the code. How to work
on it is in `CONVENTIONS.md`.

## Remaining work

### App layer
- A server for the devtools UI (`src/devtools`): `DevToolsService`, and
  `CapConnService`, which lists, watches and loads ppspp captures (the page
  reads the old `CapConnLog` format, not `.ppcap` dumps).
- The UI warns a user whose device clock is set far enough wrong to break
  links and records, judged against the server's or peers' time, and says
  how to fix it.
- Measure Safari's edge back swipe on the device lab's iPhone: in a
  Safari tab, in portrait and landscape, with the main panels swapped and
  not. Then set the layout's back-swipe guard from it: its band
  (`BACK_SWIPE_EDGE_PX`), or no guard.
- Show emotes in the Android app with `strims-emote-stage`, through
  `strims-mobile`'s uniffi, as the Linux app does (`src/ui/emotes`).
  - Layers cross uniffi as records, and pixels are read by pointer.
  - A `Decoder` for GIFs and SVGs, and `Glyphs` for emoji.
  - The chat setting "Animate emotes", following the system's "Remove
    animations", through `Show::motion`.
  - Then measure on a phone, with `compare --bench`'s chat of 40, and set
    `Limits::draw_rate` and `Limits::redraw_interval` from it.

### Chat logic shared by the apps
One crate holds how chat behaves, and each app keeps its platform's own
composer, message list and menus. In order, before the Linux composer:

- Make the crate, on `strims-chat`'s parser (`text`), without the server's
  dependencies. It takes state and returns data, and knows no toolkit:
  - a message's spans, whole and while it's typed;
  - completion: text and cursor in, groups and what each replaces out;
  - commands, and what each does;
  - which messages combine, are ignored, highlighted or hidden;
  - links: `strims://` ones, the services' and shortened ones;
  - viewers' colours.
- Move the Linux app to it, from `format.rs`, `command.rs`, `links.rs` and
  `chat.rs`, then the Android app, from its Kotlin, through
  `strims-mobile`'s uniffi.
- Keep cases for each part as JSON that the web's tests read too, as
  `strims-emote`'s `sheets.json` is. Then decide whether the web uses the
  crate through wasm.

### Linux app
`apps/linux` follows the web UI's PC stories. In order: the composer and the
messages, which share the inline drawing of emotes, then the rest.

- **Composer.**
  - Wrap the text.
  - Draw emotes, with their modifiers, and emoji inline, each deleted and
    stepped over as one unit.
  - Format while typing: greentext, code, spoilers, links, tags, names, /me.
    Check spelling.
  - Completion: emoji, tags and `:` search; modifiers after an emote; groups
    with headings and pictures; from one character; Tab and the arrows cycle
    candidates in place; the whole word under the cursor is replaced; Tab
    works with the helper off.
- **Messages.**
  - Clicking an emote opens its details: picture, code, contributor, link.
  - Twitch, YouTube and AngelThump links show the service and channel, open
    in the app, and have an icon that opens the site; `strims://` links go to
    their page.
  - Combos grow with their count, animate hits and mark finished ones; a
    click anywhere in the message joins.
  - Tagged links take the tag's colour.
  - Viewer indicators: bar, dot, array or off.
  - Failed whispers have an icon; timestamps a full-date tooltip; clicking a
    mentioned name also selects the author; hidden emotes are dimmed.
- **Chat settings.** Compact emote spacing, viewer indicator style, include
  mentions when focused, visibility of tagged users, emote previews in
  completion.
- **Translations.**
- **Pictures given as URLs.** Decide whether to load them, which tells their
  hosts who is looking; embeds have no others.
- **Activity monitor.** Chart the player's buffer, lag and bitrate, which are
  rows of text.
- **Short invite codes.** Serve `InviteLink.GetInvitation`, then open them.
- **SCSS.** Compile it in a process of its own, so that functions that use
  themselves can be let through.
- **By hand.** Full screen on a real desktop, a camera, the desktop's
  notifications, a screen reader, Twitch VODs, and a stream from another
  machine.

### Android app
What the web UI shows on a phone and the app (`apps/android/`) doesn't, then what
checks it.
- **Links.**
  - Claim the web UI's host in the manifest, once it has one, with an
    `assetlinks.json` there; the app opens only `strims://host/path` until
    then. Make links to share from it.
  - Serve `/api/invite`, which the app asks for an invite's short code
    (Targets, invite shortlinks).
- **The phone's own node** (`crates/strims-mobile`), for a profile with no
  server address.
  - Try it on a phone: sign in, join a network, play a stream, then see its
    heat, battery and data use.
  - Keep it running in the background while a stream plays, with a
    foreground service, and stop it when nothing does.
  - Follow the phone between networks on a phone: whether its server links
    dial again at once, and WebRTC links form on mobile data.
  - Let the user set the upload cap on a metered network, now 50 kB/s.
  - Cast its streams: serve them on the LAN for as long as a cast lasts.
  - Build it for x86_64, for emulators.
- **Reconnecting.** A connection to a server that drops signs the user
  out; dial again and sign in with the stored credentials.
- **Player.**
  - Play each codec on a phone, with its sound, for hours: HEVC, AV1 and
    Opus have only been demuxed or tested by their formats.
  - Check casting with a phone and a receiver; the tests fake both.
  - Host the page embeds play in; the app has a stub. Check YouTube
    playback and start times on a phone, and give Twitch's player the
    400x300 it asks for in portrait.
- **Chat messages and the composer**, on the Rust libraries they are to
  share with the other apps.
  - Draw emote modifiers and emotes' style sheets, which are CSS.
  - A tap on the newest message, if it's one emote, starts a combo. Combos
    are no one's: not dimmed, tagged or highlighted; they show the time and
    the web's animations, and joining one sends its last text.
  - Links to streams read as `twitch/name` and open in the player, in rooms
    and whispers. The shared parser recognises them: one Rust recogniser of a
    URL's service, id and start time replaces the patterns of
    `src/lib/directory.ts` and the app's `Embeds.kt`, and search calls it
    too. The reader's own node sets the stream on the link's entity, as it
    does viewed listings, over whatever a server sent. The web UI and the app
    draw what the entity says.
  - The same recogniser takes links to the web UI's own pages, by their path
    on any host, in place of the app's `Links.kt`.
  - An entry in Android's share menu opens a shared link the recogniser
    knows, and asks first when the network doesn't list the stream.
  - Links in a tagged message are underlined in the tag's colour.
  - Select and copy a message's text. Mark a failed whisper with an icon a
    screen reader reads.
  - An emote's details on a tap: large, its code, its contributor.
  - Compact emote spacing keeps tall emotes from stretching the line.
  - Format the draft as it's typed, delete an emote whole, keep suggestions
    while typing, suggest emoji, send with a swipe up.
  - Flair, whispers inside rooms and banned messages, each with its
    setting, which the web UI has but doesn't act on either.
- **Settings.** Style sheets are plain CSS only, for want of a Sass
  compiler and autoprefixer.
- **Translations.** Have German, Hungarian and Chinese speakers translate
  the keys their languages lack in `assets/locales`, for the web UI and the
  app at once (`src/lib/i18n.test.ts` counts them).
- **Releases.** Sign the release build, and give the app a launcher icon.
- **Tests.**
  - On a phone and a tablet: the QR scanner's camera, the keyboard with the
    menus and forms, cutouts, a password manager, the document picker's file
    names, a hardware keyboard.
  - A pass with TalkBack.
  - A CI job that builds the app and runs `verifyRoborazziDebug`.

### Video
- **Services.**
  - The VideoIngressShare service isn't served; it needs a design
    (discovery under a key and salt, the caller's identity from its vpn
    certificate, quotas on the host's ingest and upload, the client and its
    UI). The ingress form hides its `service_network_keys` until then.
  - Egress: each Data message of the RPC path allocates; an RPC stream on
    the writer's own node replays the live window from its tail, and
    should start near the head.
  - `SwarmReader` and `SwarmWriter` close themselves on drop with
    `try_send`, so a full node command queue loses the close and leaks the
    slot; a cancelled `create_swarm` or `add_swarm` leaks the same way.
- **Stream ends.** A viewer that joins after a stream's END starts at the
  newest chunk, padding, and never sees it. A writer keeps its swarm
  `END_LINGER` after signing its END, blind to whether any peer took it;
  keeping it until peers hold the END's chunk needs a ppspp API reporting
  which peers hold a bin.
- **Players.**
  - The deadline-aware request scheduler (Swarm, item 4) reads the native
    player's playout position, from `UnitsPlayer`'s map of presentation to
    publish times.
  - `UnitsPlayer`'s window path batches by hand; move it onto `feed.ts`'s
    `WindowBatches`.
  - HE-AAC and PCE-layout audio get no silence fill, in the player or HLS:
    their holes stretch the last frame, which puts Chromium out of sync by
    the hole. HLS fills holes only retroactively, so audio that stops for
    good while video goes on ends its segments short; Safari doesn't start
    a variant whose segments carry video and no audio (seen with a feed
    whose audio ran 49 s behind its video in tag order), and HLS has no
    silence that follows the video as the player has.
  - Untested: iOS 17's window ManagedMediaSource fallback, the iPhone's A/V
    sync through the silence fill, and the rendition choice on an iPad,
    with a real directory's listing latency, and while casting. A
    rendition the worker's MediaSource refuses after the window accepted
    its type fails through the player's restarts and isn't remembered.
  - Measure the iPhone's playback energy (native player and swarm node)
    with pymobiledevice3 once the phone can be plugged into a host.
  - The low-latency player stays opt-in (`?player=lowlatency`): it costs
    about 1.5x the CPU on Chromium and 2-3x on Firefox, which has no track
    generator. Revisit if Firefox ships `VideoTrackGenerator`; before it
    becomes a default anywhere, replace its ±2% resampled rate control,
    which is audible in music, take its target's limits from the delivery
    SLO as `LiveEdge` does, and measure device CPU and iOS's display
    latency under `VideoTrackGenerator`.
  - A delivery pause past the lag stalls `UnitsPlayer` twice: Chromium
    plays again at about 0.4 s buffered, before `LiveEdge`'s seek at the
    target, and stalls again while delivery catches up. Hold the stall to
    one freeze that ends at the target lag buffered.
  - `UnitsPlayer.restart()` drops its reason: log it and keep the last one
    in `stats()`.
  - `UnitsPlayer`'s `publishLag` reads the writer's clock against the
    viewer's: sync the two first.
  - `VideoControls`' `remoteButtons` slot holds the rendition menu too;
    name it for what it holds.
- **Signing.** A unit signed early sends no padding, so its interval
  trades only signatures a second against sign waits: re-choose
  `UnitSigning`'s intervals and `SMALL_BELOW_BPS` (the `sign` tier with u1
  and u8 at t100-t300, on both sides of 750 kbit/s; only 1- and 8-chunk
  units).
- **Capture.** Turning the iPhone during a capture, and screen capture on
  real devices, are untested; a capture started upside down
  (landscape-secondary) isn't caught by the aspect check.
- **Renditions.** OBS multitrack sources, switching renditions by
  bandwidth, and large forward jumps in FLV tag times are left.
- **Subtitles.** CC1 only; 708 is carried but not decoded; AV1 sources'
  T.35 captions are lost in their H.264 renditions. Safari's in-band 608
  ignores the erase code, so each caption shows until the next. ffmpeg
  reading the multivariant playlist skips the first subtitle segment. One
  subtitle language: `onTextData`'s `trackid` and `language` are ignored.
- **Cast and AirPlay** play HLS egress; neither has played on a real
  receiver.
  - Check on a Chromecast that its default receiver plays Opus in fMP4
    HLS, low-latency playlists and the subtitle renditions, and whether it
    fetches from a plain-HTTP LAN address.
  - Check on an Apple TV that the handoff plays, which URL the receiver
    fetches, and whether iOS reports a receiver available before its first
    use: with uxplay it read "not-available" until picked once, which
    would hide the AirPlay button.
  - A receiver that keeps failing flips the video between wireless and
    local every few seconds; debounce, or give up after a few.
  - Cast's media title and thumbnail; an `hls_reopens` metric through
    node-core's plumbing.
  - A custom web receiver running the wasm node and `UnitsPlayer` would
    cast a stream no reachable node serves, if the receiver runtime has
    WebRTC data channels and WebAssembly and a Chromecast's CPU carries the
    node; build it only if that case matters.

### Targets
- `strims-wasm` runs a profile's node in a browser worker, and its PSI
  sessions in a second worker. Remaining:
  - the browser suites on Safari (iOS 17.1+) and Chromium; only Firefox
    has run them;
  - real devices in the suites and the testbed. A phone, or Chrome or
    Firefox on Windows where Docker's headless builds fall short (no
    hardware decoding, no HEVC), opens `e2e.html` itself over the LAN and
    dials its control socket. The `Site` then needs a LAN listener on
    HTTPS with a dev CA (`hack/tls`), since WebCodecs and AudioWorklet
    need a secure context. Safari starts audio and grants the screen wake
    lock only from a tap, so one tap does both, and the page never
    navigates so the tap lasts. The page forwards its console, and a tab
    iOS kills shows up as a reload. Nothing restarts it from the socket's
    side; pymobiledevice3 over USB could. A device's link is outside the
    testbed's shaped network;
  - one compiled module for both workers: the window compiles it once and
    posts the `WebAssembly.Module` to each, which needs the loader to
    export the asset URL;
  - `wasm-opt` in the release build; the shipped module is 5.3 MB, 1.6 MB
    gzipped.
- `strims-svc` runs one profile's node per process, on redb, and serves
  the UI's frontend over WebSocket. Remaining:
  - a Postgres `Kv`;
  - profile stores shared by several processes (cross-process change
    events, and a lease that spans them);
  - several profiles per process, on TCP and WebSocket listeners their
    nodes share, routed by profile key. Until then, a sign-up on a
    process that runs another profile creates the profile, which can't
    start until the process restarts;
  - rate limits on SignUp and SignIn, which each cost a 100k-iteration
    PBKDF2;
  - redb moved off the executor if its fsyncs show in profiles;
  - Origin checks on the API's upgrade, which accepts any origin;
  - the UI and its node must come from one build, since the frontend
    API keeps no unknown fields: the UI could send its build id when it
    connects, and the API refuse another;
  - WebSocket pings on API connections, so a UI that goes without
    closing its connection releases it;
  - an HTTP health check;
  - a Prometheus `/metrics` endpoint rendering the metrics service's
    snapshot, each mock stream reader's last segment latency among it;
  - on the HLS listener: keep-alive over HTTP/1.1, Range requests, CORS
    preflight, and a cap per address, the bootstrap API's event streams
    included, so one client's slow, idle or streaming connections can't
    hold every slot.
  - invite shortlinks: the UI's `/invite/<code>` page asks
    `InviteLink.GetInvitation` at `/api/invite`, which nothing serves:
    serve it from codes the owner mints, or point the page at the
    bootstrap API's invitations.
- Desktop: macOS and Windows apps, as apps/linux is for Linux.
- Mobile: an iOS app on `crates/strims-mobile`, with the Android app's
  screens in SwiftUI. iOS suspends an app in the background, and its node.
- strims-node's TLS runs on ring, which compiles C, so each desktop and
  mobile cross build needs a C toolchain for its target.

### Dependencies
- On or after 2026-11-21, turn on pnpm's 7-day release age gate: uncomment
  `minimumReleaseAge` in `pnpm-workspace.yaml`. It waits because the
  lockfile holds versions from the week before 2026-11-14 (oxlint,
  oxlint-tsgolint, prettier, sass, ws, postcss and others). Their ranges
  have no version a week old, so `pnpm update` under the gate fails with
  `ERR_PNPM_NO_MATURE_MATCHING_VERSION`. Run `pnpm update` with it on
  before committing. A dependency bumped since then that is still under a
  week old waits, or goes in `minimumReleaseAgeExclude` until it ages out.

### Visual-regression compare
- A boxed compare (`hack/storybook/check.py --port`) resolves its
  `--compare` ref again inside the box (`build_base(args.compare)`), so a
  ref that moves mid-run sends it to build a base in the box's read-only
  tree. Land the fix, faef0bd0 on branch `check-box-base-ref`, when the
  UI work resumes.
- The light mode's captures of `Chat/Emote`'s All and `Directory/Grid`'s
  Many differ between a story switched in place and one in a fresh
  document (`--leaks`). Find the cause.

### Capture
- Captures from the app's page node (OPFS, or dumps streamed to the UI).
- A capture runs for its node's life, from a driver flag. A runtime
  toggle (the Debug service's config) is a stored-record change.
- Tell a pull answer from a duplicate push in the receiving side's tap;
  today that takes the sender's dump.
- A mode that keeps DATA messages' headers and drops their payloads.
  Dumps grow about as fast as the node's traffic, nearly all of it
  incompressible payload; this would cut them about eightfold.

### Fuzzing
- Property tests bound most parsers, but nothing is fuzzed with coverage
  guidance, and random bytes rarely pass a magic number or a length check.
  Give every parser of bytes from peers, the network, publishers or files
  a cargo-fuzz target at the entry point that reaches it (a nightly
  toolchain beside stable, for the targets alone), seeded from the golden
  vectors and the tests' synthetic inputs:
  - ppspp's wire messages and the capture reader; strims-chunkstream's
    layouts; strims-rpc's framing and the protobuf messages it decodes;
    vnic's frames and session descriptions; vpn, network and kademlia
    messages; directory listings and transfer records; chat's message
    parser; dao's stream keys; strims-crypto's key and signature
    decoding; strims-webrtc's STUN parsing.
  - Video: the RTMP server's byte stream and the parsers it reaches; the
    unit-format reader over the chunked layout; the HLS routes;
    strims-player's remuxer and demuxer.
  - A short run of each target in `hack/check.sh --full`, and long
    campaigns on the sim farm (quoted with `farm.py estimate`). Each
    crash becomes a regression test beside its parser's property tests.

### Sim suite
- `suite.py farm --refs` runs every arm, the base included, though an
  earlier farm run may hold the base's rows at the same cells; only
  `score` reuses them, by hand. Reuse a matching base by itself: find a
  run whose arm builds the same code for the cell's sim at the same cell
  and env, run only the new arms at that run's seeds, and score them
  against its rows.
  - Match on code, not commits: a rebase changes the sha and keeps the
    code. `build_key` hashes everything under `crates/`, docs and crates
    the sim doesn't build included; key on the sources of the sim's
    dependency closure.
  - Where the code differs only in strims-sim's harness, which should
    leave the timeline alone, rerun the base at a couple of the run's
    seeds and reuse the rest only if their traces match.
- Define the verdict's trees criterion for the legacy controller's pull
  mode, whose runs count 0 push hits.
- Retire the vendored turmoil (`third_party/turmoil`). Check back on
  upstream (tokio-rs/turmoil) once its turmoil-net stack lands: the
  harness API (#299) and the swap onto it (#296). Then drive turmoil-net
  directly from strims-sim's WAN scheduler, without turmoil's topology,
  or move to a release whose topology doesn't walk every pair of hosts
  each step.
- Retire the vendored sctp-proto (`third_party/sctp-proto`) once
  upstream's `Endpoint::connect` (algesten/sctp-proto) takes the time and
  str0m passes it its own, and upstream takes a deterministic mode:
  seedable draws (initial TSNs, tags, cookies) and a deterministic hasher
  for the payload queues' chunk maps.
- Keep dimpl's DTLS flight timers counting from their sends
  (algesten/str0m, algesten/dimpl): have str0m pass dimpl its time before
  each DTLS receive and poll, or dimpl take `now` in `handle_packet`.

### Swarm
Hybrid (`PushMode::Hybrid`) is the design: push trees carry the stream
and pull repairs what they miss. Its seed is the adaptive seed
(`SeedAllocation::Adaptive` with `SeedQos::ByAllocation`), whose reports
judge its holders; every hybrid node declines silent peers. The groups
are in priority order, and so are the items in each. Ideas already tried
and dropped are in `TRIED.md`.

1. **Ship it.** Swarms run Hybrid with the adaptive seed by default, and
   each later trial should measure against the defaults it would change.
   - Choose a media swarm's stream count from its bitrate, on
     strims-sim's media cells. An ingest could take the bitrate from the
     publisher's metadata, a capture from its encoder.
   - Confirm or revise the chunk and munro sizes and the stream count at
     2-minute streams on strims-sim.
   - Streams whose bitrate swings widely trail what they did with the
     early units' padding sent (`sign-sens` at u8,t300, 32 seeds:
     1500v:s1.2 lag p99 x1.05-1.14; overload x1.14 [1.02,1.27]). Relays'
     meters and written peaks read the quiet scenes, and over 8-chunk
     units the last streams of each half of 16 go 3-18 s without data at
     1500v. Try relay readings that count a unit's data-less chunks, as
     the store rate does.
   - Emit every stream's chunks at a steady cadence whatever the
     bitrate, padding what a quiet scene leaves (padding is elided, so a
     data-less chunk costs little), so a neighbour can predict when a
     chunk is held: speculative requests to peers that haven't announced
     a chunk, and declared lag summaries in place of HAVEs, assume it.
   - Replace HAVEs with declared lag summaries and an arrival model:
     speculative requests to peers that haven't announced a chunk, which
     adapt when a peer's lag trend breaks (halvings, joins, parent
     changes), while a chunk the asked peer declares takes the ordinary
     request round. Give every HAVE consumer a model-based replacement,
     measured with no HAVEs at all, judge the model by its prediction
     error against true holds (`simdb.py forecast-report`), and fit the
     requests to the one-window answer cap (`max_pending_requests`).
     Tune the collapse cures (first waves, repair stalls) only after.
     At the next rebase of the HAVE-removal lines (decl, p4tf) onto
     main, keep `timeouts_honest`, `seed_timeouts` and
     `timeouts_dishonest` at main's meaning. Give the lines' inclusive
     total of timed-out and speculative requests a name of its own, and
     suffix its parts (`request_timeouts`, `timeouts_spec_*`) with
     `_honest`. Declare each of these names on main with `sims = []`.
   - Give the seed a meter that reads a bucketed uplink's sustained rate,
     scored with realistic buckets on (`STRIMS_SIM_UPLINK_BURST=profiles`).
     Rescreen `meter-ytf-rebase` (the packet trains in `TRIED.md`) with
     those buckets on. Keep `simdb.py criterion` met over the testbed
     tier's cells, for native and for browsers, when a twin model changes.
     Its targets: in each group, for `truth_bps` and `seed_upload`, a
     ratio within 0.90-1.10 and 80 % of the cells within 0.80-1.25; for
     `seed_budget`, a rank correlation of at least 0.8, floor-mode shares
     alike within cells (a cell-stratified exact p of at least 0.05, of a
     group's total, which misses shifts that cancel between its cells), and
     within each state holding 20 % of the testbed runs a ratio whose 95 %
     interval lies within 0.90-1.10, with 8 testbed repeats a cell against
     32 twin seeds. Choose the relays'
     meter change after measuring the viewers' gap to a known uplink
     (`STRIMS_SIM_KNOWN_UPLINK=viewers`). A meter reads the uplink whatever
     the node sends, never by probes timed behind its own bursts.
   - Score a seed's budget that the uplink meter drives on the measuring
     tiers, and on cells that exercise its cut (`uplink_meter::node`, "A
     budget it drives"): an audience that grows, or leaves and comes back, a
     stream of varying bitrate, an uplink that falls and comes back with
     more neighbours than copies, where a cut can still lock, a one-copy
     seed with a child slower than its pushes, whose backlog can hold an
     uncut budget and, once it pays for two, end in a cut that locks, a
     seed that gains and loses a second hybrid swarm, whose meter then
     changes, and one whose driver reads no levels, which has the busy
     time's meter until a child reports (`upload_meter`). Until then
     `UploadMeterKind::Uplink` is experimental.
   - Rescreen on strims-sim's measuring tiers the relay meter changes
     dropped on the ppspp sim's results, which have no queue below the
     runner: a relay reading bounded by a smaller multiple of its peak
     write rate than `RELAY_GROWTH` (`thin`'s `peak2`); shedding while its
     links' latest round trips show a queue as well as on busy time
     (`thin`'s `shedq`); and an idle relay admitting past its reading on
     its interior stream alone (`relay-probe-c`).
   - Make a relay that many links ask much of read its uplink. In
     strims-sim's `wan_relay`, 100 viewers in New York: with the relay in
     Singapore (235 ms) on a 400 Mbit/s uplink, its busy time reads 82 %
     (25 % beside them), so it reads 121 Mbit/s and carries 110 while its
     viewers miss frames, though its links are window-bound in 3 % of
     samples, as beside them; the ceiling sets in from about 40-70 ms
     (London's relay carries 160 of 400). Beside them, with the viewers on
     2 Mbit/s uplinks, it reads busy 66-70 % and carries 190-225 Mbit/s of
     350-550 while they miss frames. Busy time counts the uplink busy while
     any link holds a write past its 16 KiB mark, and the long links hold
     one in 9 % of samples (2 % beside them). Under the flow controller
     (`STRIMS_SIM_CONTROLLER=flow`) the relay beside them and London's
     carry what their viewers lack.
   - Make the flow controller send a far relay's viewers what they lack.
     In strims-sim's `wan_relay`, 100 viewers in New York on 4 Mbit/s
     uplinks, a relay in Sao Paulo (118 ms) carries 185-198 Mbit/s on
     uplinks from 400 to 1200 Mbit/s while 41-63 % of its viewers' minutes
     are bad at 1250 ms and they upload half their uplink, short of the
     0.72 they reach beside a starved near relay. One in Singapore (235 ms)
     carries about 140 Mbit/s and delivers 0.79-0.90. London's (72 ms)
     carries what its viewers lack (`relay-fit-long.toml`, 8 seeds). At
     6ae5400f3 Singapore's links were window-bound in 3 % of samples, with
     130 KiB of window, 32 KiB unacked and nothing unsent in 96 %, so the
     relay sent all it was given. infra/PLAN.md's fit of the distance
     penalty past 72 ms waits on this.
   - Make flow's stream rate hold steady on a steady stream. `StreamRate`
     counts the newest signing time's chunks as they arrive, so a relay
     whose streams arrive apart reads `wan_relay`'s constant 4 Mibit/s
     4-13 % low and back with each 250 ms write. At Dallas 250-280 Mbit/s,
     20-34 % of the subscriptions the relay sheds go while it reads high.
   - A relay with few links reads a standing queue once each backs up a
     window, so its drained reading is what those links deliver, not its
     uplink: star-3-10's viewers (20 Mbit/s uplinks) read about 550 KB/s
     and declined extra streams at half that. Clamping on the least latest
     excess across its links lost a thin relay's own queue (`TRIED.md`).
   - Thin relays collapse on browsers. Behind a 10 Mbit/s seed, 15 viewers
     on 3 Mbit/s uplinks in a full mesh (256 KiB/s, 4 KiB chunks and 32 KiB
     munros: `collapse_thin_relays`'s cell, healthy on TCP): on the Docker
     testbed's 16 browsers every viewer falls about 16 s behind, and the
     browser twin collapses all 32 seeds, though with the egress pacer it
     delivers 99.6 % of the stream (73.5 % without). Each of a relay's
     peers costs its uplink as data alone doesn't: its HAVE frames and
     probes, and a SACK for nearly each packet sent (dcSCTP sets the I bit
     while a window is under ten packets), and a full mesh leaves each
     association a fifteenth of the uplink. Browsers held to nine peers
     were cured on both (`TRIED.md`), but a fixed budget fits one config:
     the cure is a pool that follows from what a node's links and hardware
     sustain (Network construction, in Open questions).
   - Rerun the Docker testbed's five-node mesh (`mesh-b`, `mesh-margin`),
     whose seed's push children filled its uplink, on today's seed budget,
     and reproduce what remains in the sim.
   - Pushes queue toward a peer whose connection is backed up past one
     window, to ppspp's cap, and are dropped as stale only when written;
     and a viewer that falls a window behind sends its neighbours messages
     they count as invalid (strims-sim's slow viewer).
2. **A residential seed at a real bitrate.** Behind a cable seed at
   6-8 Mbit/s honest viewers lag several times what they do behind fiber.
   - **Pull from a constrained seed.** Its neighbours pull the newest
     chunks from it several times over. Candidates, none a wire change:
     answer a fresh chunk to a bounded number of neighbours, by the seed's
     own count of what it sent; cancel the requests already queued at a
     peer whose answers lag; gate pull from the seed by deadline.
   - **Joins' backlogs.** A joiner's backlog delays the others' live
     arrivals: find whether the seed's uplink or the joiner's requests take
     the time. Backlog chunks are never announced, so viewers joining the
     same GOP can't serve each other (`collapse_join_backlog_hold`).
   - **Holders' shares under pull.** `SeedQos::ByAllocation` gives a lone
     holder 1000 / (1000 + 50 × the other neighbours) of the uplink,
     which with 32 neighbours is barely what a 6 Mbit/s copy needs. A
     holder's weight should cover its pushes whatever the neighbour
     count.
   - **Protocol overhead.** Score each candidate with `suite.py --rank
     overhead`. Request runs of chunks, not one at a time (no wire
     change). Ping per peer, not per channel: one ping loop per peer in
     the runner, riding the first channel payload written to it, would
     feed every channel's controller to that peer (no wire change); it
     changes what the controllers see, so gate it on strims-sim's WAN
     cases. A controller keeps a round trip through the peer's queues
     that arrives whether or not its requests are answered; vnic's echoes
     skip those queues.
3. **Greedy peers.** Liars and colluders, most of their cost on the
   child side.
   - **Pull from liars.** A liar still gets requests when the channels
     expected to answer sooner have no room, and LEDBAT's floor reopens
     its window after each timeout.
   - **HAVEs past the head.** A HAVE far past the stream's head moves a
     non-seed's newest bin time and prunes its bin times, so deadlines
     and HAVE lags lose their start until the stream catches up. It
     needs a bound on how far past the newest chunk a peer may announce.
   - **Liars after a bar.** Each time a bar lapses the liar takes a copy
     again until the reports bar it once more; reports judge only peers
     the seed feeds, so a barred peer can't show it serves first.
   - **A holder's link decides whether its votes count.** Read whether the
     seed's pushes kept up from what a holder can't slow, not from its own
     link, so a liar that holds back the pushes to it can't void its
     reporters' votes.
   - **Colluders.** A verdict is a majority over a holder's reporters, so
     greedy viewers that praise a liar or defame an honest holder decide
     it where they outnumber its honest reporters: holders with few (far
     ones, and at 6 Mbit/s those whose children aren't the seed's
     neighbours). Weigh a reporter by how long the
     seed has seen it announce, or require a quorum that grows with the
     reporters seen; decide whether colluders join the default greedy
     mix.
   - **ANNOUNCE's reach** (Wire changes, ppspp), then **holders nobody
     grafts onto**: a far holder can relay to nobody, and keeps its copy
     while no reporter votes on it.
   - **A viewer among peers that serve nothing.** An honest viewer whose
     peers all serve it nothing (free riders, liars) seeks other peers.
     Test it with `echo_greed_eclipse`: a viewer whose peer slots are full
     of links to such peers, with discovery running as well.
4. **Pull on lossy, sparse and mobile paths.** The worst scenarios after
   a constrained seed, where pull does the most repair.
   - **The silence after a timeout.** LEDBAT's minimum window, under a
     chunk, leaves a channel asking for nothing for `FLOOR_LOSS_HOLD` after
     a timeout, which costs pull-heavy cells tail lag and stalls joins
     (`collapse_join_backlog_hold`). Find what it buys there, likely a
     congested peer left to its pushes, and keep the silence for that
     alone.
   - **Deadlines from the player.** Once `UnitsPlayer`'s position reaches
     the scheduler (Video, Players), a chunk's deadline is its publish time
     plus the player's target lag: wait longer for pushes while pull can
     still meet it, and skip chunks no peer can meet.
5. **Push-tree refinements.** Smaller or narrower costs.
   - Slow parents are detected late, so `sim_push_slow_parent`'s p99 can
     still pass 1 s on some seeds. The upload meter's 2 s busy window
     takes about 1.5 s to reach `SHED_UTILIZATION`, a child's deadline
     stretches with its parent's lag up to `DEADLINE_MAX`, and
     `PRUNE_MIN_AGE` and `SWITCH_HOLD` shield a new parent.
   - Push loops fed by pull: a peer that pulled our newest chunk from
     elsewhere passes the graft rule while its parents pass through us,
     and the silent-parent prune breaks the loop late where parents lag.
   - Push bypassing congestion control: judge it on the window model
     (`STRIMS_SIM_TCP`).
   - **Copies by region.** Try a scenario whose nearest neighbours share
     one path or access network.
   - **Allocations.** `TimeSet` allocates per node (one ring entry per
     munro would do); the data queue's `BTreeMap` index allocates;
     `channel_stats` sizes binmaps from their debug dump.
   - **Record swarms.** Chat's and the directory's event and asset swarms
     run pull only (`PushMode::Off`). Measure Off, EagerHave and Hybrid on
     a chat-like workload (sparse, small, signed records) before they take
     the default.
6. **The admitting seed** (`SeedAllocation::Admission`). Decide whether
   it stays; while it does:
   - a startup window: before its upload and store rate are measured it
     admits more than a constrained uplink carries, and at 6 Mbit/s its
     pushes go stale. The adaptive seed's window counts whole copies at
     holders; this one needs slots, with shedding down to it;
   - it keeps a liar's slot for as long as it asks (the silence rule
     declines free riders); the silent-holder rule is the adaptive seed's.

### strims-ppspp defects
- Remove the unused `add_stream_close`.

### strims-network defects
- A member whose certificate is still provisional waits `RENEW_RETRY`
  after any failed renewal, a relay's busy refusal (`MAX_FORWARDS`)
  included, so a crowd joining one relay at once stalls for minutes.
  Retry a provisional member's failed renewal after `FORWARD_INTERVAL`
  plus jitter, backing off to `RENEW_RETRY`.

### strims-vpn defects
- A search finds a swarm only through hosts linked to its members, so one
  far from them is broadcast. Publish a record towards its hash too, on
  three paths, stored at every host on the way; withdraw it the same way
  and on shutdown; shorten its life, as no link says its host left; and
  drop the broadcast (`search_flood`). Then let hosts store the answers
  they pass back, ageing from the publisher's timestamp, with a withdrawal
  remembered as long as the record could live.
- The hash table never hands its records to a newly linked host closer
  to the key, so a host without its own copy misses a record once newer
  hosts outrank its holders, until the next republish. Send a new link the
  records it is closer to.

### strims-chat defects
- A whisper whose state write fails stays ENQUEUED outside the delivery
  queue until the queue is reseeded (a lease change or a lagged store
  subscription).
- A server left unserved at `Config::max_served` starts only when its
  record changes or the control restarts.
- A client stream that moves between a served and a read server reads the
  event window again, so it can repeat recent messages.
- `WatchWhispers` doesn't resend the records that changed while it lagged;
  the UI reads them again with `ListWhispers`.

## Open questions

- **Network construction.** Which peers a node shares and when, when it
  makes and drops links, and how many it keeps: a budget that is the
  node's equilibrium under its uplink, hardware and network, not a
  constant, with byzantine peers under an honest majority and no gain from
  defecting. strims-sim's organic mode (`STRIMS_SIM_DISCOVERY`, the `net`
  and `net-hostile` tiers) builds topologies from discovery, and its
  peer pool (`pool.rs`, experiment flags) holds the policies under trial.
  - The pool to port to the node's app layer: `pool-role` with eviction
    past the budget, trials (`pool-trial`), the starving rule and sampled
    index answers.
  - Cure the lag ramps that still collapse the `net` tier's runs (the
    verdict keeps counting them).
  - Strong relays belong beside the source from the first wave; neither a
    findable seed nor a seed allocation by reports gets one there in time
    (`TRIED.md`). Find how trees formed around residential holders absorb
    one losing its uplink.
  - Liars still gain: a relay seldom asks its children for anything, so
    the silence rule doesn't reach a liar leaf, and challenging children
    for what they announced failed (`TRIED.md`); what a child serves its
    own neighbours shows only in the reports.
  - Still missing from the sim: referrals on refusal and prune,
    squatters, sybil colluders and poisoners, and NAT, setup-latency and
    CPU models. Make sampled index answers the default, and port the
    winning pool to the node's app layer once it holds.
- **Link and peer housekeeping:**
  - cache host certificates until near expiry;
  - QoS: a per-link gate if per-session blocking shows up in profiles;
    per-link and per-class rate limits; MTU vs exact backlog hints; a
    neutral starting weight for new non-ppspp writers;
  - make vpn `VerifyMode::Enforce` the default; it is `Off`;
  - lossy transports report loss, so direct vpn links can get a backup copy;
  - peer-exchange topology hints that suggest links to shorten long paths;
  - decide whether any app needs to stop a broadcast from being relayed;
  - two dials between a pair that cross leave it no link, as vnic keeps a
    host's newest link at each end (bootstrap clients dialing each other,
    an app's dial racing an exchange, a dial outliving its exchange): give
    vnic each link's direction, which node-core knows (`dialed`), and of
    two links the two ends made, keep the lower host id's dial;
  - take peer exchange's `LinkOffer` and `LinkAnswer` only encrypted
    (`M_ENCRYPT`), whose pair key names the sender, so a plaintext offer in
    another host's name can't hold an exchange that blocks linking to it;
  - a host that switches networks abruptly can't relink to its peers until
    their ICE gives up on the dead links (25 s and more): they refuse its
    offer (`ERR_PEER_LINK_OPEN`). Accept an offer from a current peer, which
    sends one only once it has lost the link, unless it crossed a link just
    coming up;
  - an answerer sends its own descriptions only once its dial of the
    offer fails, and a dial that hangs lasts `dial_timeout`, as long as
    `LINK_TIMEOUT`: bound the answerer's dial well under it, so the other
    direction gets its turn within the exchange;
  - `connect_peer` policy belongs to the app layer; the node never initiates
    it. Transfer discovery asks to link to every host a search finds, with
    no budget across transfers;
  - lowering the peer budget keeps the peers already connected; decide
    whether it should close the excess, and which peers go;
  - peers that mix invalid data or false HAVEs with valid data are only
    backed off; scoring or disconnecting them is app policy;
  - whether a ppspp frame error should drop the peer rather than close its
    transfers until it relinks, and a minimum link MTU, since chunks that
    don't fit a frame are dropped.
- **WebRTC send buffering.** strims-webrtc's buffered amount includes
  unacked bytes, so the node's cap also limits throughput per RTT. It needs an
  unsent-only count, a configurable low threshold, per-connection RTT, cwnd
  and counters, a per-socket reflexive-candidate cache, and explicit
  offer/answer calls. A WebRTC link also holds up to `max_buffered_amount`
  (256 KiB) in FIFO order below QoS, about 420 ms at 5 Mbit/s: the queue
  that ppspp's frame cap keeps short on TCP links. Measure what it costs
  on the testbed with browser viewers.
- **A Chromium node's channel writer.** Decide what strims-wasm's
  `DcSocket::send` waits for once its own cap refuses a write on
  Chromium, whose page reads a channel's `bufferedAmount` as it counts it:
  `bufferedamountlow` at the pacer's mark, a poll of the amount, or the
  cap alone. Judge it on the testbed's thin stars by the seed's push waits
  and its meter.
- **Held writers.** Order a host's held writers: a fresh writer can pass one
  that waits over its mark and under the cap.
- **Key material hygiene.** Private keys live in prost `Vec<u8>` fields and
  aren't zeroized.
- **NAT traversal.** Measure how many pairs of native, browser and phone nodes
  fail to link directly, and decide whether ICE-TCP (RFC 4571), which str0m
  doesn't support, is worth adding for them. No TURN servers: relaying a pair's
  traffic defeats p2p distribution. Such a pair trades through peers both reach.
- **wasm memory budget.** The default live window is 2^16 × 1 KiB = 64 MiB per
  swarm, a chat's asset swarm grows up to 32 MiB for each room a node
  reads or serves, and a viewed video swarm or a capture holds 32 MiB. Set
  per-swarm budgets and a global cap before the wasm target ships.
- **Swarm cache cost.** Importing a chat room's asset cache verifies up
  to 32 MiB on the node task, and storing one seals up to 32 MiB on the
  executor. Measure both on wasm.
- **Simulation coverage and fidelity.**
  - Waking an idle node to answer a query is a poll of its task and can shift
    later passes, so a sim's sampling cadence changes its trace. Make query
    wakes leave the schedule untouched, or keep treating the cadence as a
    scenario input.
  - Have the twin's controller ask a host ahead of that host's own work at
    the same instant, as a testbed node's line ask is polled ahead of its
    frame writer (strims-testbed node.rs's biased select), so a seed's
    meter is read in the pass that takes its second's write. The live
    oracle's commands and an idle node's wakes would reach the node a step
    earlier, so judge it as a fidelity change, by its sim–real
    correlation.
  - strims-sim's swarm counters and clean-input check read each channel's
    counters while it's open, so they're lower bounds: move them onto the
    runner's totals, which keep closed channels'.
  - Close the window model's gaps against the testbed's bare TCP bench
    (`hack/testbed/benchsuite.py`): the holders' losses beside each
    other's bursts, the holders' probe round-trip tails and the uplink
    cut's twin (the testbed tier's halve cells). Build HyStart's
    ACK-train exit with what it needs, each packet's own arrival at the
    receiver and the quickacks Linux sends while the receive window grows,
    for the holders' slow-start overshoot (`holders-10`'s second holder in
    its first seconds). Check the idle links' small frames the uplink queue
    loses behind the holders' bursts (`holders-10`) with the shaper's
    replay of the testbed's offered packets. Build the remaining
    departures from Linux's TCP (CUBIC's reset at a timeout, lost
    retransmissions, F-RTO) if the bench shows they matter.
  - Through a halving of the seed's uplink the testbed fell into the
    lock-in deeper than its twin, and its round trips there ran 1.4 times
    the sim's. Recheck with today's frames; if the gap holds, find the
    per-byte overhead on the seed's link.
  - The access-link profiles' rates, delays and loss are typical figures,
    not measured (`strims_wan::access`); LTE's and Starlink's loss comes
    in bursts at assumed figures (LTE's fades of 50 ms every 4 s, the
    30 % Starlink loses for 120 ms at each reassignment;
    `Access::profile`'s docs), and jitter changes every 20 ms per end.
    Measure them where the app runs on links of each kind.
  - Score the twin against the testbed per access link class (`run.sh`'s
    `SEED_LINK` classes, strims-wan's `testbed` specs): the testbed's runs
    fold into the sim's tables (`simdb.py testbed`), and `twin_fit_of`
    compares their twins with them. Each switched model goes on by
    default once it improves the sim–real correlation (testbed, bench,
    twin): the access kinds' buckets (`STRIMS_SIM_UPLINK_BURST=profiles`),
    framing (`STRIMS_SIM_FRAMING`), slots (`STRIMS_SIM_UPLINK_SLOTS`) and
    capacity traces.
  - Draw a timer's lateness by the delay it was armed for, where the
    timer bench's probe reads it so (`timer_fit_of`'s `by_delay`): a
    browser's short timers armed from a timer's continuation, and a
    native node's longer sleeps. Draw it below the millisecond: the model
    draws whole ms and sits about half a ms below a real timer's lateness,
    which runs on within its ms, so the node task, the writer and the host
    pacer fail the bench's mean alone.
  - Draw a timer's lateness by its host's load, where the timer bench's
    runs beside a competing upload read it later than its idle runs
    (`timer_fit_of` per condition), and by its node's own work: fit a
    busy browser seed's host pacer polls from its timer log.
  - Measure where a browser runs a held writer's timer callback against
    the node task's macrotask yield (strims-wasm's `yield_now`), which
    strims-sim's host pacer turns take to come after it
    (`net::QUIET`'s third round).
  - Draw a browser seed's hold start by the writes its frame writer's
    pass made before the hold (about 21 µs a write on the testbed's
    halve-15-20), below the millisecond; and give a start to the holds a
    pass doesn't meet (after a release, after a poll's turn).
  - Fit the write path bench (`write_fit_of`, from 20 s and 4-30 s)
    under `Scenario::pacer_pass_start`; stamp the frame writer's pass's
    node hand-offs at the pass's start, where its link writers wait for
    it (stage 2); start the host's page clock (`net::PageClock`) there,
    so the pass's writes spread from its start, and arm a held write's
    first poll by it (stage 4's host holds); draw the pass start and its
    holds' starts below the millisecond, as the item above, so that a
    pass whose writer ran a ms late meets its holds in the writer's ms
    as often as the testbed's; draw the hold start by the host's load;
    and refit the held writes' hold share (`late::held_model`) once the
    pass start is drawn below the millisecond. Then turn the pass start
    on by default where `write_fit_of` fits it better than without.
  - Find why a loaded browser seed's host pacer holds its frame writer's
    pass in fewer periods in the twin than on the testbed (the timer
    bench's loaded cells: `timer_runs_of`'s hold starts a run), and
    model it.
  - Model a loaded machine's timer stalls (tens to hundreds of ms, one
    node's or every node's at once, which a host's other load makes and
    a host of its own doesn't) once a measure of users' machines says
    how often they come: host-wide stalls drawn per run across its hosts
    at once, a node's own per host.
  - Fit Firefox's lateness to a plain page's timers: the timer log
    serves the page cross-origin isolated, where a Firefox node's line
    timer and writes run less late, through `Date.now()`, and its seed's
    allocation checks slip less often than on a plain page, as a user's
    is served (the farm's `testbed-timers-control` matrix; a native
    node's and a Chromium node's don't move). Read a plain page's
    timers by `Date.now()` alone, as its lines' `tick_late_ms` and
    `write_late_ms` do, and its writers without the timer probe, as a
    Chromium seed's is fit (`crate::late`'s probe-off model): the
    bench's runs keep the probe on, and beside it a Firefox seed's
    writes run less late than without it (the control's runs with the
    log on).
  - Find why the twin's seed's allocation checks slip a 100-ms tick more
    often than the testbed's native seed's and less often than its
    browser seeds' (`alloc_step_fit_of`), and fix the sim's side.
  - At 20 Mbit/s the twin's seed serves more children, keeps a larger
    budget and cuts its copies less often than the testbed's. Find the
    cause and model it; the seed's budget is one of the meter search's
    measures (Swarm, item 1).
  - The WAN model lacks what the testbed's classes build beyond a FIFO:
    DOCSIS-PIE (cable's `aqm=pie`), a home router's fq_codel or cake
    (`router=`), and a trace's varying delay (`delay=`).
  - Neither side gives a downlink its access kind's shaper: the testbed's
    link classes build the uplink's modem alone (`SLOW_DOWN_KBIT`'s tbf
    caps viewer 1's downlink with a 3028-byte bucket), and the WAN
    model's downlinks drain at their rate with no bucket. Add downlink
    shapers to both.
  - Browser peers collapse more often than TCP peers (the `browsers` tier,
    `STRIMS_SIM_RTC`), most in thin relays and the WAN cells, where SCTP's
    Reno holds a long, lossy path's window low. Mixed audiences (a native
    seed reaching browsers over WebSocket) wait for tuning once swarms stop
    collapsing.
  - Measure, as a tier cell, how often a viewer falls behind its one
    WebRTC association (`wan_webrtc_channels`): on LTE or Starlink, and on
    a long path.
  - A data channel's message holds one frame, and sctp-proto (str0m) ends
    each in a short chunk alone in its packet; ending messages at the
    sender's chunk boundary past their frames would save those packets.
  - Fit the bare bench's WebRTC links (the window model's data channels,
    `wan::sctp`'s `SctpProfile`s) to the testbed: Chromium's first-second
    losses, `bufferedAmount` steps and chunk sizing; Firefox's shortfall
    at a holder's share of the uplink; and both browsers' resends to
    str0m's receiver. The testbed's runs of a case vary: score against
    repeats.
  - Close the rest of the twin's link-open gap to the testbed
    (`link_open_fit_of`), which comes before DTLS: time the first relay
    post as the testbed's where the pages' measured offer times leave it
    off, and the relay legs, the answer's reaching its offerer over the
    relay among them (twin_steps). Give their turns the writes that
    still wait the net's next step, the Chromium seed's after its
    viewer's reply to its first data and the viewers' after the seed's
    166-byte packet, and the setup writes that aren't a data channel's;
    let one step's writes on a link keep their own stamps, so a
    Chromium viewer's COOKIE ECHO leaves ahead of its first data
    (`model_rtc::Turns`). Find why C6 browsers' twin viewers open
    earlier than the testbed's.
  - Find why the testbed's native and browser seeds' uplink queues hold
    more than the twin's through the whole run, its joins among it (bins'
    `seed_up_queue_ms`), and model it: a native seed's SYN-ACKs and a
    browser seed's STUN binding responses wait behind it. Read it with
    the 20 Mbit/s seed item above and the bare bench's `seed-20` case
    (hack/testbed/bench/seed-20.sched).
  - Seed a window-model flow's srtt and min_rtt from its handshake, as
    Linux's `tcp_synack_rtt_meas` does.
  - Run or model network membership before transfers, on the testbed
    and in the twin, as a deployed node has it: its transfers learn a
    peer's network only from `NodeEvent::NetworkPeerAdded`, which
    strims-network's membership run emits after its debounce, Negotiate,
    PSI on the broker channel (a worker's in browsers, `max_sessions`
    at once) and Open, where strims-testbed's peers module and
    strims-sim's hosts put each peer on `()` as it links. First measure
    PeerAdded to NetworkPeerAdded on deployed native and browser nodes.
    The same item takes the other peer services a deployed node's links
    carry from their start: replication, bootstrap's `GetPublishEnabled`
    (one call a link) and the transfers' discovery.
  - Judge the twin's Chromium seed's written rate (halve-7-20, 31 to
    70 s) at enough seeds to separate it from each run's mix of its low
    and high states before fitting it, and its channel and host holds at
    equal bytes written. Then fit against the quiet hosts' runs:
    `write_fit_of`'s failing stages, stage 1's runner among them, and the
    buffered amount at writes (`sctp_fit_of`'s reading 2).
  - Close the dcSCTP twin's remaining gaps to the testbed's browser
    seeds: the calm 10 Mbit/s runs' queue drops and drain rate on the
    SCTP bench (`sctp_fit_of`'s readings 6 and 5, against the testbed's
    runs with the SCTP log off), halve-7-20's seed capacity reading after
    the step, and halve-15-10's queue drops in its first wave.
  - Charge a Chromium host's network thread for the packets it takes in:
    its DATA and SACKs are handled there (WebRTC's
    media/sctp/dcsctp_transport.cc:744-747), where the model charges only
    the packets it sends. Measure what an inbound packet takes on a
    Chromium viewer that receives and relays, and charge it.
  - Find out whether a Firefox host's data channels send through one
    thread, and what a packet takes of it, from a Firefox seed's captures
    (PCAP=1) and Firefox's sources, and give `SctpProfile::FIREFOX` what
    they show.
  - Find why strims-sim's swarm changes mode between a 1 ms turmoil step
    and the default 250 µs (`Scenario::tick`): whether the sim assumes a
    1 ms step somewhere, whether b73596e2c's clock fix (hosts' clocks
    advance by the step) is the cause, or whether the node's choice
    between pushing a chunk and answering a request for it depends on how
    fast it reacts. Compare the seed's pushes and answers a run at a 1 ms
    step and at 250 µs with the testbed's.
  - Browser timing tables (`timers`, `channel_writes`,
    `channel_buffered`, `channel_reads`): build them only if the
    testbed–twin fit shows browser timing matters.
  - Every pair a sim links can reach each other. A model of peers that
    accept no inbound links (an untraversable NAT) would show what they
    cost the mesh and the seed's allocation, and whether either should
    treat them as leechers.
- **Network membership.**
  - A peer that shares no network after a run, or after a `Close`, stays
    linked; decide whether membership should close it, given replication
    and transfers.
  - Renewals sign under a new root the CA doesn't log, so a full-chain
    `Find` can't rebuild a renewed certificate's chain.
  - The server config's `root_cert_ttl_secs` and `peer_cert_ttl_secs` are
    unused.
  - A member whose certificate has expired can't renew: the CA verifies it
    in full. Decide how a lapsed member rejoins.
  - The CA's records live on the device holding the server config and
    don't replicate.
  - A network whose record gains a server config after its first write
    gets neither the owner's CA records nor its directory admin record.
- **Bootstrap.**
  - A published membership has no alias, and the CA keeps no record of
    it (no `NetworkPeers` entry), so its holder can't renew at the CA.
    The publisher could record it.
  - A peer is asked `GetPublishEnabled` once per link, so a change to
    its bootstrap config reaches linked peers when they relink.
  - `PeerService.ListNetworks` is unimplemented.
- **Directory.**
  - A refresh rewrites every listing, snippet images included, into an
    event swarm whose window is 2 MiB. Images may belong in the asset
    swarm, named by the digests a snippet's signed body carries.
  - Snippet servers answer any member; decide whether only the directory
    server's host may subscribe.
  - A member whose event reader falls behind resets its view; only the
    fake-host tests cover that, not whole nodes.
  - A listing keeper stopped while its publish is in flight can leave the
    listing on the server until the publisher's session expires.
  - AngelThump's API takes one username per request, so every embed load
    costs a request per AngelThump listing, up to `Limits::max_listings`.
  - Embed loads don't track the APIs' quotas (YouTube's daily units,
    Twitch's rate limit): a load runs every `embed_load_interval` however
    many listings there are, and a refused batch is retried only at the
    next load.
- **Replication.**
  - A device that never syncs again keeps every log from collection;
    deleting the device frees them. Decide whether logs should expire.
  - Tombstones last as long as their logs, so after collection a write
    from a replica that missed a deletion can bring a record back.
  - Two devices that each record the same network under different ids
    keep their own record, since replicas can't see which one holds the
    CA.
  - Change events don't cross browser tabs sharing a store, so other tabs'
    views go stale until they reload.
- **WebRTC determinism.** DTLS bytes vary between same-seed runs, and with
  them a heap reading taken during a handshake, because dimpl draws its
  ECDHE keys from `OsRng` and its DTLS 1.2 randoms carry the wall time.
  Byte-level reproducibility needs dimpl to take a seedable rng and a
  settable random time upstream.

## Wire changes

No deployed peers constrain these, so each lands directly, without a dual
stack or a version gate.

### vnic
- Replace AES-CFB without a MAC with AEAD or Noise.
- Add proof of possession of the host key in the handshake.
- Make keepalives mandatory. Every node sends them already, so the
  tolerance for peers that never do (`IdleOk` and the drivers' readers
  that honour it) can go. Port 65535 stays reserved.

### vpn
- Make message IDs unique across networks, replacing the 16-bit seq that
  restarts on each start.
- Widen the 16-bit body length.
- Authenticate headers (AAD).
- Check trailer timestamps against replay.
- Bound trailer length and add a hop-limit field.
- Authenticate unencrypted senders, which prevents reflection.
- Don't trust the publisher's clock in hash-table conflicts.
- Add a signed link-state message with a capability bit, and cheap per-hop
  authentication.
- Use or remove `Rejection`.

### ppspp
- Make HAVE claims verifiable.
- Stamp DATA at send time, not after the sender's queue.
- STREAM_REQUEST: add an expiry or lease plus a rate limit. STREAM_CLOSE:
  add a reason. Number each request and echo the number in STREAM_OPEN and
  STREAM_CLOSE, so a CLOSE for a superseded request can't close the latest.
- Announce the interior stream.
- Mark pushed DATA and echo send times.
- ANNOUNCE's reach: a report names the reporter's direct parent and
  reaches only the seed's own neighbours, so a holder whose children
  aren't among them goes unjudged (at 6 Mbit/s the seed links to 32 of
  100 viewers). Name the reporter's root holder, carried down the tree,
  or relay reports up the tree, signed by viewer identities the seed can
  check.
- Add an epoch counter: `Writer::reset` within one millisecond keeps the
  epoch, so peers don't reset.
- Bump the protocol version.

### network
- Give runs an id, and answer `Negotiate` with the key count, so a stale
  message can't join a later run.
- Frame the broker stream per run, so a failed run's bytes can't reach the
  next.

### transfer
- Add the channel to `Close`: a close can't name the announce it undoes,
  so a delayed one stops a later binding, and each side must send one
  call per (peer, transfer) at a time.

### Key derivation
Run the X25519 shared secrets that key vnic links and vpn messages through a
KDF before using them as AES keys, or use per-message keys.

### PSI
- Fix the cuckoo hash. Hash function 0 reaches only `nbins/gcd(256, nbins)`
  bins, so runs fail at random and need retries.
