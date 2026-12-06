// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! One browser node of the calibration testbed (`hack/testbed/`): a
//! headless Firefox or Chromium running strims-wasm's node, driven like
//! strims-sim's native `testbed_node`. It runs in the node's container.
//!
//! ```text
//! testbed_browser --index <i> --topology <file> --web <dir>
//!                 [--browser-bin <path>] [--secs <s>] [--start <unix ms>]
//!                 [--rate <bytes/s>] [--chunk <bytes> --munro <bytes>]
//!                 [--units <chunks per signature>] [--join-at <s>] [--arrive]
//!                 [--hosts <dir>] [--capture <dir>] [--player <file>]
//!                 [--cpu-profile <dir> [--cpu-profile-at <s>]
//!                  [--cpu-profile-secs <s>] [--cpu-profile-us <us>]]
//!                 [--forecast] [--spec] [--parent-checks] [--timer-log [--timer-probe]]
//!                 [--link-log] [--trace-sctp <file>] [--controller <name>]
//! ```
//!
//! The node's kind (`firefox` or `chromium`) comes from the topology
//! ([`strims_testbed::topology`]). The harness serves the bundle in `--web`
//! (`npx webpack --mode production --env TARGET=wasm-testbed`) on
//! 127.0.0.1, and opens its `e2e.html` in the browser (`firefox`, or
//! `chromium`, on `PATH` unless `--browser-bin` says), so the page's
//! control and bundle traffic stays on loopback and the container's only
//! other interface, the shaped one, carries every link. Over the page's
//! control socket (the protocol of strims-wasm's `e2e` module) it:
//!
//! 1. starts the node with node `<i>`'s profile key, in the testbed
//!    network, keeping the records strims-sim's tables take (its stats
//!    bins and parent log, with `--forecast` and `--spec` its
//!    scheduler's forecast log and its request and seed logs, with
//!    `--parent-checks` its parent checks, and with `--timer-log` its
//!    timers as they fire, and with `--link-log` its links' I/O as it
//!    happens, as testbed_node's flags do, the page then served
//!    cross-origin isolated,
//!    [`Site::serve_isolated`](strims_testbed::browser::Site::serve_isolated)),
//!    running the swarm controller `--controller` names in ppspp's
//!    registry, as testbed_node's flag does (`legacy`, the default; a name
//!    the registry lacks is refused before the browser starts, and a node
//!    whose `started` names another, or names none under another than the
//!    legacy one (a page built before `started` echoed the controller,
//!    which runs the legacy one), fails the run; under another than the
//!    legacy one its parent, forecast, request and seed logs stay empty,
//!    its bins' legacy counters `null`, and its meter's readings `null`
//!    where its swarm takes none),
//!    and has it run the testbed's swarm, with `--timer-probe` the timer
//!    probe too (strims-testbed's `node::probe`)
//!    (`testbed`), with
//!    `--arrive` as a viewer that arrives into the running stream
//!    ([`Settings::arrives`](strims_testbed::node::Settings::arrives));
//! 2. dials the relay over WebSocket, and once the network knows the link
//!    (1 s), writes the node's host id into `--hosts`;
//! 3. at `--join-at` seconds after the start, makes the node's links
//!    ([`Topology::plan`]) all at once (the topology module's docs say
//!    why): WebSocket dials, and peer exchanges once the other node's
//!    host id is in `--hosts`, each retried until it links.
//!
//! The node's line per second goes to stdout as the page's lines worker
//! writes it (strims-wasm's `e2e`), with
//! `cpu_ms` the CPU time of the browser and every process below it,
//! `post_ms` the page's clock as it posted the line, and `host_t_ms` the
//! harness's clock when the line arrived: the page's clock and the
//! container's agree when `host_t_ms` stays a few ms past `post_ms`. Everything else (the browser's output, the node's errors and
//! peers) goes to stderr, each event of the page's with the harness's
//! clock ahead of it: among them the page's `rtcTiming` (its
//! connections' signalling, `src/web/wasm.ts`'s `SignalTiming`) and the
//! node's `connecting` (its `atMs` when the command came), and the
//! harness's own `ask` of each peer exchange as it sends it. The harness ends 5 s after the stream does,
//! like `testbed_node`, and kills the browser; it fails (`testbed_browser:
//! <error>` on stderr, exit status 1) once the node doesn't start or runs
//! another controller than `--controller` names, and once the page says
//! its lines worker died.
//!
//! With `--units`, the stream is media in the unit format
//! ([`strims_testbed::media`]): the page plays what the node reads through
//! the baseline player, whose worker the node feeds as an app page's node
//! feeds its player (a player that restarts takes the stream from the next
//! whole record), and its `player` events, a JSON object a second of
//! the player's stats and the video's events, go to `--player`, one line
//! each with `rel_ms` (the page's `postMs` less the start) and `host_t_ms`
//! added.
//!
//! With `--capture`, the node captures its ppspp traffic as a native
//! node's `--capture` does, and the harness writes what the page sends of
//! it to `<dir>/<host id hex>-<n>.ppcap`. It reads on for
//! [`CAPTURE_GRACE`] after the last line, so the capture's last flush
//! arrives before the browser is killed.
//!
//! With `--trace-sctp` (Chromium only), Chromium's dcSCTP logs every
//! packet its data channels send and receive
//! ([`strims_testbed::sctp::CHROMIUM_FLAGS`]), and the harness writes each
//! to `<file>` as a JSON line ([`strims_testbed::sctp::Packet::json`]) in
//! place of its log message on stderr, which ends with the browser's
//! output, the lines it couldn't read counted there. Chromium then runs
//! with `TZ=UTC`, so its log's local time is the UTC the observer reads.
//! The log costs Chromium's network thread about 0.17 ms a full packet and
//! slows its sending (the sctp module's docs).
//!
//! With `--cpu-profile` (Chromium only), Chromium listens for the DevTools
//! protocol on 127.0.0.1:[`CDP_PORT`], and from `--cpu-profile-at` seconds
//! after the start (default 30) for `--cpu-profile-secs` (default 30) the
//! harness samples the page and every worker it runs (the node's) with V8's
//! profiler, every `--cpu-profile-us` (default 500), and writes each one's
//! profile to `<dir>/cpu-<i>-<target>.cpuprofile` (DevTools' format) and
//! the targets' URLs to `<dir>/cpu-<i>.targets`. A profile holds only what
//! runs on the target's thread: the browser's SCTP, DTLS and ICE run on its
//! own threads.

#![allow(clippy::print_stdout, clippy::print_stderr)]
// Indexing a `serde_json::Value` by key gives `Null` for a missing key.
#![allow(clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use strims_ppspp::SwarmControllerKind;
use strims_testbed::browser::{Bundle, Site, args as browser_args, firefox_profile};
use strims_testbed::native::{now_ms, read_host, tree_cpu_ms, write_host};
use strims_testbed::record::BIN_MS;
use strims_testbed::sctp::{CHROMIUM_FLAGS as SCTP_FLAGS, Line as SctpLine, Observer};
use strims_testbed::shape::RATE;
use strims_testbed::topology::{BIND_PORT, Kind, Link, Topology, key_of, network_key};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;

/// How long the page has to load and compile the wasm module.
const PAGE_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a command's answer may take.
const STEP: Duration = Duration::from_secs(30);
/// The e2e node's vpn ports, which the testbed doesn't use.
const ECHO_PORT: u16 = 20_000;
const REPLY_PORT: u16 = 20_001;
/// How long the harness reads the capture after the last line: two of the
/// node's flush intervals.
const CAPTURE_GRACE: Duration = Duration::from_secs(2);
/// A capture file's size before the next, as `testbed_node`'s.
const CAPTURE_FILE_BYTES: u64 = 512 << 20;
/// The first byte of a message of capture bytes (strims-wasm's `e2e`).
const CAPTURE_BYTES: u8 = 0x01;
/// The first byte of a message of the node's line (strims-wasm's `e2e`),
/// which the post time (8 bytes) follows, then the line.
const SAMPLE: u8 = 0x03;

struct Args {
    index: usize,
    topology: String,
    web: PathBuf,
    browser_bin: Option<PathBuf>,
    secs: u64,
    start_ms: Option<u64>,
    rate: u64,
    /// When a viewer joins, in ms after the start (`--join-at`, seconds).
    join_at_ms: u64,
    arrive: bool,
    hosts: Option<PathBuf>,
    capture: Option<PathBuf>,
    chunk: Option<u64>,
    munro: Option<u64>,
    units: Option<u64>,
    player: Option<PathBuf>,
    cpu_profile: Option<PathBuf>,
    cpu_profile_at: u64,
    cpu_profile_secs: u64,
    cpu_profile_us: u64,
    forecast: bool,
    spec: bool,
    parent_checks: bool,
    timer_log: bool,
    timer_probe: bool,
    link_log: bool,
    trace_sctp: Option<PathBuf>,
    controller: SwarmControllerKind,
}

impl Args {
    /// Whether a log reads the page's high-resolution clock (the timer
    /// log, the link log), so the page is served cross-origin isolated
    /// ([`Site::serve_isolated`]): every log that reads it names itself
    /// here.
    fn fine_clock(&self) -> bool {
        self.timer_log || self.link_log
    }
}

fn args() -> Result<Args, String> {
    // The testbed's settings come from its command line.
    #[allow(clippy::disallowed_methods)]
    parse(std::env::args().skip(1))
}

/// The settings of the command line `args`, its flags and their values.
fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut it = args.into_iter();
    let mut a = Args {
        index: usize::MAX,
        topology: String::new(),
        web: PathBuf::new(),
        browser_bin: None,
        secs: 180,
        start_ms: None,
        rate: RATE,
        join_at_ms: 0,
        arrive: false,
        hosts: None,
        capture: None,
        chunk: None,
        munro: None,
        units: None,
        player: None,
        cpu_profile: None,
        cpu_profile_at: 30,
        cpu_profile_secs: 30,
        cpu_profile_us: 500,
        forecast: false,
        spec: false,
        parent_checks: false,
        timer_log: false,
        timer_probe: false,
        link_log: false,
        trace_sctp: None,
        controller: SwarmControllerKind::LEGACY,
    };
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        let num = |v: String| v.parse::<u64>().map_err(|e| format!("{flag}: {e}"));
        match flag.as_str() {
            "--index" => a.index = num(value()?)? as usize,
            "--topology" => a.topology = value()?,
            "--web" => a.web = value()?.into(),
            "--browser-bin" => a.browser_bin = Some(value()?.into()),
            "--secs" => a.secs = num(value()?)?,
            "--start" => a.start_ms = Some(num(value()?)?),
            "--rate" => a.rate = num(value()?)?,
            "--join-at" => a.join_at_ms = secs_ms(&value()?)?,
            "--arrive" => a.arrive = true,
            "--hosts" => a.hosts = Some(value()?.into()),
            "--capture" => a.capture = Some(value()?.into()),
            "--chunk" => a.chunk = Some(num(value()?)?),
            "--munro" => a.munro = Some(num(value()?)?),
            "--units" => a.units = Some(num(value()?)?),
            "--player" => a.player = Some(value()?.into()),
            "--cpu-profile" => a.cpu_profile = Some(value()?.into()),
            "--cpu-profile-at" => a.cpu_profile_at = num(value()?)?,
            "--cpu-profile-secs" => a.cpu_profile_secs = num(value()?)?,
            "--cpu-profile-us" => a.cpu_profile_us = num(value()?)?,
            "--forecast" => a.forecast = true,
            "--spec" => a.spec = true,
            "--parent-checks" => a.parent_checks = true,
            "--timer-log" => a.timer_log = true,
            "--timer-probe" => a.timer_probe = true,
            "--link-log" => a.link_log = true,
            // What run.sh stamps the run with (topology::JOIN_LINKS); a
            // binary from before it, which made its links one at a time,
            // refuses the flag.
            "--join-links" => {
                println!("{}", strims_testbed::topology::JOIN_LINKS);
                std::process::exit(0);
            }
            "--trace-sctp" => a.trace_sctp = Some(value()?.into()),
            "--controller" => {
                a.controller = value()?.parse().map_err(|e| format!("{flag}: {e}"))?;
            }
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if a.index == usize::MAX || a.topology.is_empty() || a.web.as_os_str().is_empty() {
        return Err("--index, --topology and --web are required".to_owned());
    }
    if a.chunk.is_some() != a.munro.is_some() {
        return Err("--chunk and --munro go together".to_owned());
    }
    if a.parent_checks && a.capture.is_some() {
        return Err("--parent-checks takes the tap --capture would".to_owned());
    }
    Ok(a)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("testbed_browser: {e}");
        std::process::exit(1);
    }
}

/// The port Chromium serves the DevTools protocol on, with `--cpu-profile`.
const CDP_PORT: u16 = 9222;

/// A DevTools protocol connection to the browser: commands by id, and the
/// events that came while it waited.
struct Cdp {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    next: u64,
    events: Vec<Value>,
}

impl Cdp {
    /// Connects to the browser's socket, which Chromium printed
    /// ([`DEVTOOLS`]).
    async fn connect() -> Result<Cdp, String> {
        let url = DEVTOOLS
            .get()
            .ok_or("Chromium printed no DevTools socket")?;
        let (ws, _) = tokio_tungstenite::connect_async(url.as_str())
            .await
            .map_err(|e| format!("{url}: {e}"))?;
        Ok(Cdp {
            ws,
            next: 0,
            events: Vec::new(),
        })
    }

    /// Runs `method` in `session` (the browser's own without one) and
    /// returns its result.
    async fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.ws
            .send(Message::text(msg.to_string()))
            .await
            .map_err(|e| format!("{method}: {e}"))?;
        loop {
            let Some(m) = self.ws.next().await else {
                return Err(format!("{method}: the socket closed"));
            };
            let Message::Text(t) = m.map_err(|e| format!("{method}: {e}"))? else {
                continue;
            };
            let v: Value = serde_json::from_str(&t).map_err(|e| format!("{method}: {e}"))?;
            if v["id"] == id {
                if !v["error"].is_null() {
                    return Err(format!("{method}: {}", v["error"]));
                }
                return Ok(v["result"].clone());
            }
            if !v["method"].is_null() {
                self.events.push(v);
            }
        }
    }

    /// Reads events for `span`.
    async fn drain(&mut self, span: Duration) {
        let deadline = tokio::time::Instant::now() + span;
        while let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout_at(deadline, self.ws.next()).await
        {
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && !v["method"].is_null()
            {
                self.events.push(v);
            }
        }
    }
}

/// Samples the page and its workers for `secs`, every `us`, and writes
/// their profiles into `dir` (see the module docs).
async fn cpu_profile(
    dir: &std::path::Path,
    index: usize,
    secs: Duration,
    us: u64,
) -> Result<(), String> {
    let mut cdp = Cdp::connect().await?;
    let targets = cdp.call(None, "Target.getTargets", json!({})).await?;
    let page = targets["targetInfos"]
        .as_array()
        .and_then(|t| t.iter().find(|t| t["type"] == "page"))
        .ok_or("no page target")?;
    let attached = cdp
        .call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": page["targetId"], "flatten": true }),
        )
        .await?;
    let page_session = attached["sessionId"]
        .as_str()
        .ok_or("no page session")?
        .to_owned();
    let mut sessions = vec![("page".to_owned(), page["url"].clone(), page_session.clone())];
    let mut seen = vec![page["targetId"].clone()];
    cdp.call(
        Some(&page_session),
        "Target.setAutoAttach",
        json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
    )
    .await?;
    cdp.drain(Duration::from_millis(500)).await;
    for e in std::mem::take(&mut cdp.events) {
        let info = &e["params"]["targetInfo"];
        if e["method"] == "Target.attachedToTarget"
            && !seen.contains(&info["targetId"])
            && let Some(s) = e["params"]["sessionId"].as_str()
        {
            seen.push(info["targetId"].clone());
            let kind = info["type"].as_str().unwrap_or("target");
            let label = format!("{kind}{}", sessions.len());
            sessions.push((label, info["url"].clone(), s.to_owned()));
        }
    }
    for (label, _, s) in &sessions {
        // V8 takes a new interval only while it isn't sampling; with the
        // old one (1 ms) the profile is coarser, nothing more.
        if let Err(e) = cdp
            .call(
                Some(s),
                "Profiler.setSamplingInterval",
                json!({ "interval": us }),
            )
            .await
        {
            eprintln!("cpu profile: {label}: {e}");
        }
        for method in ["Profiler.enable", "Profiler.start"] {
            if let Err(e) = cdp.call(Some(s), method, json!({})).await {
                eprintln!("cpu profile: {label}: {e}");
            }
        }
    }
    eprintln!("cpu profile: {} targets from {}", sessions.len(), now_ms());
    tokio::time::sleep(secs).await;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut list = String::new();
    for (label, url, s) in &sessions {
        let r = match cdp.call(Some(s), "Profiler.stop", json!({})).await {
            Ok(r) => r,
            Err(e) => {
                eprintln!("cpu profile: {label}: {e}");
                continue;
            }
        };
        let file = dir.join(format!("cpu-{index}-{label}.cpuprofile"));
        std::fs::write(&file, r["profile"].to_string())
            .map_err(|e| format!("{}: {e}", file.display()))?;
        list.push_str(&format!("{label} {url}\n"));
    }
    let file = dir.join(format!("cpu-{index}.targets"));
    std::fs::write(&file, list).map_err(|e| format!("{}: {e}", file.display()))?;
    eprintln!("cpu profile: written at {}", now_ms());
    Ok(())
}

/// The browser, killed when this drops.
struct Browser(Child);

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The page's control socket: commands out, events to every subscriber.
#[derive(Clone)]
struct Control {
    commands: mpsc::UnboundedSender<Value>,
    events: broadcast::Sender<Value>,
}

impl Control {
    /// Sends `cmd` and waits for the first event `f` accepts; `None` on a
    /// timeout or an `error` about the command.
    /// Sends `cmd` and waits for the event `f` takes, or its error: one of
    /// its kind naming its target (a dial's `uri`, an exchange's `hostId`),
    /// so a failure answers its own command alone of those at once.
    async fn ask(&self, cmd: Value, f: impl Fn(&Value) -> bool) -> Option<Value> {
        let mut events = self.events.subscribe();
        let kind = cmd["type"].clone();
        let target = ["uri", "hostId"].map(|k| (k, cmd[k].clone()));
        let failed = |e: &Value| {
            e["type"] == "error"
                && e["command"] == kind
                && target.iter().all(|(k, v)| v.is_null() || e[*k] == *v)
        };
        let _ = self.commands.send(cmd);
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(e)) if f(&e) => return Some(e),
                Ok(Ok(e)) if failed(&e) => return None,
                Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
            }
        }
    }

    /// Dials `uri` until it links.
    async fn dial(&self, uri: &str) {
        loop {
            let cmd = json!({"type": "dial", "uri": uri});
            if self
                .ask(cmd, |e| e["type"] == "dialed" && e["uri"] == uri)
                .await
                .is_some()
            {
                return;
            }
            eprintln!("dial {uri} failed; again");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Exchanges with `host` through the relay once; false when it didn't
    /// link (the host refused, or the exchange failed).
    async fn exchange(&self, host: &str) -> bool {
        let mut events = self.events.subscribe();
        let cmd = json!({"type": "connectPeer", "hostId": host});
        eprintln!("{} ask {cmd}", now_ms());
        let started = self
            .ask(cmd, |e| e["type"] == "connecting" && e["hostId"] == host)
            .await;
        // An error: the node's peer budget is spent. Not started: the host
        // is already a peer, or the exchange that will link it runs.
        let Some(started) = started else {
            return false;
        };
        if started["started"] == false {
            return true;
        }
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(e)) if e["type"] == "peerAdded" && e["hostId"] == host => return true,
                Ok(Ok(e)) if e["type"] == "exchangeClosed" && e["hostId"] == host => {
                    if e["outcome"] == "Connected" {
                        return true;
                    }
                    eprintln!("exchange with {host}: {}", e["outcome"]);
                    return false;
                }
                Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return false,
            }
        }
    }
}

/// A capture's files as the page sends them.
struct CaptureFiles {
    dir: PathBuf,
    /// By file index. Bound: the capture's files.
    files: BTreeMap<u64, BufWriter<File>>,
}

impl CaptureFiles {
    fn new(dir: PathBuf) -> Result<CaptureFiles, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(CaptureFiles {
            dir,
            files: BTreeMap::new(),
        })
    }

    /// `captureOpen`: file `file` of the node named `node` starts.
    fn open(&mut self, node: &str, file: u64) {
        let path = self.dir.join(format!("{node}-{file}.ppcap"));
        match File::create(&path) {
            Ok(f) => {
                self.files.insert(file, BufWriter::new(f));
            }
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }

    /// A message of capture bytes: the file's index, then its bytes.
    fn write(&mut self, msg: &[u8]) {
        let mut file = 0u64;
        let mut at = 1;
        for (i, &b) in msg.iter().enumerate().skip(1).take(10) {
            file |= u64::from(b & 0x7f) << (7 * (i - 1));
            at = i + 1;
            if b < 0x80 {
                break;
            }
        }
        let Some(f) = self.files.get_mut(&file) else {
            eprintln!("capture bytes for file {file}, which didn't open");
            return;
        };
        if let Err(e) = f.write_all(msg.get(at..).unwrap_or_default()) {
            eprintln!("capture file {file}: {e}");
        }
    }

    fn flush(&mut self) {
        for (i, f) in &mut self.files {
            if let Err(e) = f.flush() {
                eprintln!("capture file {i}: {e}");
            }
        }
    }
}

/// Copies `pipe`'s lines to stderr, on a thread, and with `sctp` the
/// packets dcSCTP's observer logs among them to its file
/// ([`strims_testbed::sctp::Observer`]) instead. The thread ends as the
/// browser closes the pipe; [`Relay`] waits for it.
fn relay_output(pipe: impl Read + Send + 'static, tag: &'static str, sctp: Option<File>) -> Relay {
    let (done, wait) = std::sync::mpsc::sync_channel(1);
    // A blocking pipe, read until the browser closes it.
    #[allow(clippy::disallowed_methods)]
    std::thread::spawn(move || {
        let mut sctp = sctp.map(|f| (Observer::default(), BufWriter::new(f), 0u64));
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some((observer, out, packets)) = sctp.as_mut() {
                match observer.take(&line, now_us()) {
                    SctpLine::Packet(p) => {
                        *packets += 1;
                        if writeln!(out, "{}", p.json()).is_err() {
                            eprintln!("{tag}: the sctp file took no more");
                            sctp = None;
                        }
                        continue;
                    }
                    SctpLine::Part => continue,
                    SctpLine::Other => {}
                }
            }
            if let Some(url) = line.strip_prefix("DevTools listening on ") {
                let _ = DEVTOOLS.set(url.trim().to_owned());
            }
            eprintln!("{tag}: {line}");
        }
        if let Some((observer, mut out, packets)) = sctp {
            if let Err(e) = out.flush() {
                eprintln!("{tag}: sctp file: {e}");
            }
            eprintln!(
                "{tag}: sctp: {packets} packets, {} lines unread",
                observer.unread
            );
        }
        let _ = done.send(());
    });
    Relay(wait)
}

/// A [`relay_output`] thread, waited for (a few seconds at most) as this
/// drops, after the browser's own drop closed its pipes.
struct Relay(std::sync::mpsc::Receiver<()>);

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.recv_timeout(Duration::from_secs(5));
    }
}

/// The time, in µs of Unix time.
fn now_us() -> u64 {
    // The observer's log stamps a time of day, which the harness's clock
    // dates.
    #[allow(clippy::disallowed_methods)]
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// The browser's DevTools socket, as Chromium prints it.
static DEVTOOLS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

async fn run() -> Result<(), String> {
    let a = args()?;
    let text = std::fs::read_to_string(&a.topology).map_err(|e| format!("{}: {e}", a.topology))?;
    let topo = Topology::parse(&text)?;
    let me = topo
        .node(a.index)
        .ok_or("this node isn't in the topology")?
        .clone();
    if !me.kind.is_browser() {
        return Err(format!("node {} isn't a browser", a.index));
    }
    if topo.relay.is_none() {
        return Err("a browser node needs the relay".to_owned());
    }
    let start_ms = a.start_ms.unwrap_or_else(|| now_ms() + 2000);
    let end_ms = start_ms + a.secs * 1000;

    let bundle = Bundle::read(&a.web).map_err(|e| format!("{}: {e}", a.web.display()))?;
    if !bundle.0.contains_key("e2e.html") {
        return Err(format!("no e2e.html in {}", a.web.display()));
    }
    // A log that reads the page's high-resolution clock reads it at an
    // isolated page's clamp: the page is served isolated then alone, as a
    // user's page needn't be.
    let mut site = if a.fine_clock() {
        Site::serve_isolated(Arc::new(bundle)).await
    } else {
        Site::serve(Arc::new(bundle)).await
    }
    .map_err(|e| format!("serve: {e}"))?;
    let profile = std::env::temp_dir().join(format!("testbed-browser-{}", a.index));
    let _ = std::fs::remove_dir_all(&profile);
    if me.kind == Kind::Firefox {
        firefox_profile(&profile).map_err(|e| format!("profile: {e}"))?;
    }
    let bin = a.browser_bin.clone().unwrap_or_else(|| {
        match me.kind {
            Kind::Chromium => "chromium",
            _ => "firefox",
        }
        .into()
    });
    // The testbed's page writes the node's lines in its lines worker.
    let url = format!("http://{}/e2e.html?count=1&logLevel=0&lines=1", site.addr);
    let mut args = browser_args(me.kind, &profile, &url);
    let sctp = match &a.trace_sctp {
        Some(_) if me.kind != Kind::Chromium => {
            return Err("--trace-sctp needs Chromium".to_owned());
        }
        Some(path) => {
            args.splice(0..0, SCTP_FLAGS.iter().map(|f| (*f).into()));
            Some(File::create(path).map_err(|e| format!("{}: {e}", path.display()))?)
        }
        None => None,
    };
    if a.cpu_profile.is_some() {
        if me.kind != Kind::Chromium {
            return Err("--cpu-profile needs Chromium".to_owned());
        }
        args.insert(0, format!("--remote-debugging-port={CDP_PORT}").into());
    }
    let mut command = Command::new(&bin);
    if sctp.is_some() {
        // Chromium's log stamps local time; the observer reads it as UTC.
        command.env("TZ", "UTC");
    }
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let pid = child.id();
    let _out = child
        .stdout
        .take()
        .map(|out| relay_output(out, "browser", None));
    let _err = child
        .stderr
        .take()
        .map(|err| relay_output(err, "browser", sctp));
    let _browser = Browser(child);
    eprintln!("{} opened {url} at {}", bin.display(), now_ms());

    let ws = loop {
        match tokio::time::timeout(PAGE_TIMEOUT, site.sockets.recv()).await {
            Ok(Some((path, ws))) if path == "/control?i=0" => break ws,
            Ok(Some((path, _))) => eprintln!("an unexpected socket at {path}"),
            Ok(None) | Err(_) => return Err("the page didn't open its control socket".to_owned()),
        }
    };
    let mut capture = a.capture.clone().map(CaptureFiles::new).transpose()?;
    let mut player = match &a.player {
        Some(p) => Some(BufWriter::new(
            File::create(p).map_err(|e| format!("{}: {e}", p.display()))?,
        )),
        None => None,
    };
    let (mut sink, mut stream) = ws.split();
    let (commands, mut queued) = mpsc::unbounded_channel::<Value>();
    let (events, _) = broadcast::channel(1024);
    let control = Control { commands, events };
    let send = async move {
        while let Some(cmd) = queued.recv().await {
            if sink
                .send(Message::binary(cmd.to_string().into_bytes()))
                .await
                .is_err()
            {
                return;
            }
        }
    };
    // Lines, events and capture bytes, until the line 5 s after the
    // stream's end, and with a capture, a grace after it.
    let last_rel = (a.secs * 1000 + 5000) as i64;
    // The page's lines worker's death, which ends the run.
    let mut lines_died = None;
    let receive = {
        let events = control.events.clone();
        let capture = &mut capture;
        let player = &mut player;
        let lines_died = &mut lines_died;
        async move {
            let mut until = None;
            loop {
                let next = match until {
                    Some(t) => match tokio::time::timeout_at(t, stream.next()).await {
                        Ok(m) => m,
                        Err(_) => return,
                    },
                    None => stream.next().await,
                };
                let Some(Ok(msg)) = next else {
                    break;
                };
                let Message::Binary(b) = msg else {
                    continue;
                };
                if b.first() == Some(&CAPTURE_BYTES) {
                    if let Some(c) = capture.as_mut() {
                        c.write(&b);
                    }
                    continue;
                }
                if b.first() == Some(&SAMPLE) {
                    let (Some(post), Some(Ok(line))) = (
                        b.get(1..9)
                            .and_then(|p| <[u8; 8]>::try_from(p).ok())
                            .map(u64::from_be_bytes),
                        b.get(9..).map(std::str::from_utf8),
                    ) else {
                        eprintln!("a line that doesn't read");
                        continue;
                    };
                    let t = now_ms();
                    let cpu = format!("\"cpu_ms\":{}", tree_cpu_ms(pid));
                    let line = line.replacen("\"cpu_ms\":null", &cpu, 1);
                    if let Some(body) = line.strip_suffix('}') {
                        println!("{body},\"post_ms\":{post},\"host_t_ms\":{t}}}");
                    }
                    let rel = serde_json::from_str::<Value>(&line)
                        .ok()
                        .and_then(|v| v["rel_ms"].as_i64());
                    if rel.is_some_and(|r| r >= last_rel) && until.is_none() {
                        if capture.is_none() {
                            return;
                        }
                        until = Some(tokio::time::Instant::now() + CAPTURE_GRACE);
                    }
                    continue;
                }
                let Ok(e) = serde_json::from_slice::<Value>(&b) else {
                    eprintln!("an event that isn't JSON");
                    continue;
                };
                if e["type"] == "player" {
                    if let (Some(f), Value::Object(mut o)) = (player.as_mut(), e) {
                        let t = now_ms();
                        let rel = o
                            .get("postMs")
                            .and_then(Value::as_u64)
                            .map(|p| p as i64 - start_ms as i64);
                        o.insert("index".to_owned(), json!(a.index));
                        o.insert("rel_ms".to_owned(), json!(rel));
                        o.insert("host_t_ms".to_owned(), json!(t));
                        if let Err(e) = writeln!(f, "{}", Value::Object(o)) {
                            eprintln!("player file: {e}");
                        }
                    }
                    continue;
                }
                if e["type"] == "captureOpen" {
                    if let (Some(c), Some(node), Some(file)) =
                        (capture.as_mut(), e["node"].as_str(), e["file"].as_u64())
                    {
                        c.open(node, file);
                    }
                    continue;
                }
                if e["type"] != "message" {
                    eprintln!("{} {e}", now_ms());
                }
                if e["type"] == "error" && e["command"] == "lines" {
                    *lines_died = Some(e["message"].to_string());
                    return;
                }
                let _ = events.send(e);
            }
            eprintln!("the page closed its control socket");
        }
    };
    let drive = async {
        let key = key_of(a.index);
        let mut start = json!({
            "type": "start",
            "profileKey": {
                "type": key.r#type,
                "private": hex::encode(&key.private),
                "public": hex::encode(&key.public),
            },
            "rngSeed": a.index + 1,
            "networkKey": hex::encode(network_key()),
            "bindPort": BIND_PORT,
            "echoPort": ECHO_PORT,
            "replyPort": REPLY_PORT,
            // The records strims-sim's tables take (strims_testbed::node's `rec`).
            "statsBins": { "originMs": start_ms, "widthMs": BIN_MS },
            "parentLog": true,
            "forecastLog": a.forecast,
            "requestLog": a.spec,
            "parentChecks": a.parent_checks,
            "timerLog": a.timer_log,
            "linkLog": a.link_log,
            "controller": a.controller.name(),
        });
        if a.capture.is_some() {
            start["capture"] = json!({
                "maxFileBytes": CAPTURE_FILE_BYTES,
                "tap": true,
                "label": format!("testbed-{}", a.index),
            });
        }
        let Some(started) = control.ask(start, |e| e["type"] == "started").await else {
            return "the node didn't start".to_owned();
        };
        if let Err(e) = runs_controller(&started, a.controller) {
            return e;
        }
        let mut testbed = json!({
            "type": "testbed",
            "index": a.index,
            "nodes": topo.nodes.len(),
            "startMs": start_ms,
            "secs": a.secs,
            "arrives": a.arrive,
            "rate": a.rate,
            "timerProbe": a.timer_probe,
        });
        if let (Some(chunk), Some(munro)) = (a.chunk, a.munro) {
            testbed["chunk"] = json!(chunk);
            testbed["munro"] = json!(munro);
        }
        if let Some(cps) = a.units {
            testbed["units"] = json!(cps);
        }
        let _ = control.commands.send(testbed);
        if let Some(uri) = topo.relay_uri(a.index) {
            control.dial(&uri).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            let host = started["hostId"]
                .as_str()
                .and_then(|h| hex::decode(h).ok())
                .and_then(|b| <[u8; 32]>::try_from(b).ok());
            if let (Some(dir), Some(b)) = (&a.hosts, host) {
                let id = strims_node_core::HostId::from_bytes(&b);
                if let Err(e) = write_host(dir, a.index, id) {
                    eprintln!("host file: {e}");
                }
            }
        }
        let join = start_ms + a.join_at_ms;
        tokio::time::sleep(Duration::from_millis(join.saturating_sub(now_ms()))).await;
        // Every link of the plan at once (strims_testbed::topology): each
        // dial until it links, and each exchange once, those that didn't
        // link tried again together each second.
        let (mut dials, mut exchanges) = (Vec::new(), Vec::new());
        for link in topo.plan(a.index) {
            match link {
                Link::Dial(uri) => dials.push(uri),
                Link::Exchange(j) if a.hosts.is_some() => exchanges.push(j),
                Link::Exchange(j) => eprintln!("an exchange with node {j} needs --hosts"),
            }
        }
        let dialed = futures_util::future::join_all(dials.iter().map(|uri| control.dial(uri)));
        let exchanged = async {
            let Some(dir) = &a.hosts else {
                return;
            };
            let host = |j: usize| async move {
                loop {
                    if let Some(h) = read_host(dir, j) {
                        return hex::encode(h.to_bytes());
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
            let mut unlinked =
                futures_util::future::join_all(exchanges.iter().map(|&j| host(j))).await;
            loop {
                let tries = unlinked.iter().map(|h| control.exchange(h));
                let linked = futures_util::future::join_all(tries).await;
                let mut linked = linked.into_iter();
                unlinked.retain(|_| !linked.next().unwrap_or(false));
                if unlinked.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::join!(dialed, exchanged);
        std::future::pending::<String>().await
    };
    let sample = async {
        let Some(dir) = &a.cpu_profile else {
            return std::future::pending::<()>().await;
        };
        let at = start_ms + a.cpu_profile_at * 1000;
        tokio::time::sleep(Duration::from_millis(at.saturating_sub(now_ms()))).await;
        let secs = Duration::from_secs(a.cpu_profile_secs);
        if let Err(e) = cpu_profile(dir, a.index, secs, a.cpu_profile_us).await {
            eprintln!("cpu profile: {e}");
        }
        std::future::pending::<()>().await
    };
    let deadline = Duration::from_millis((end_ms + 15_000).saturating_sub(now_ms()));
    let rest = async {
        tokio::join!(send, sample);
    };
    let ended = run_until(receive, drive, rest, deadline).await;
    if let Some(c) = capture.as_mut() {
        c.flush();
    }
    if let Some(f) = player.as_mut()
        && let Err(e) = f.flush()
    {
        eprintln!("player file: {e}");
    }
    let _ = std::fs::remove_dir_all(&profile);
    ended?;
    match lines_died {
        Some(message) => Err(format!("the page's lines worker died: {message}")),
        None => Ok(()),
    }
}

/// How the run ends: as the page's lines end it (`receive` returns: the
/// line 5 s after the stream's end came, the lines worker died, or the
/// control socket closed), as `drive` fails, with its error (the node
/// didn't start, or runs another controller than `--controller` names), or
/// at `deadline`, which covers a page that died; `rest` runs beside them.
/// Biased, as every select (CONVENTIONS): a last line that comes with the
/// deadline ends the run as the page's.
async fn run_until(
    receive: impl Future<Output = ()>,
    drive: impl Future<Output = String>,
    rest: impl Future<Output = ()>,
    deadline: Duration,
) -> Result<(), String> {
    tokio::select! {
        biased;
        () = receive => Ok(()),
        e = drive => Err(e),
        () = rest => Ok(()),
        () = tokio::time::sleep(deadline) => {
            eprintln!("the page sent no last line");
            Ok(())
        }
    }
}

/// Whether the node's `started` event says it runs `controller`: its
/// `controller` names it, or under the legacy one names none (a page built
/// before the event named its controller, which runs the legacy one). A
/// node that names another, or names none under another, is refused.
fn runs_controller(started: &Value, controller: SwarmControllerKind) -> Result<(), String> {
    match started.get("controller") {
        Some(v) if v == controller.name() => Ok(()),
        None if controller == SwarmControllerKind::LEGACY => Ok(()),
        Some(v) => Err(format!(
            "the node runs controller {v} where --controller names {controller}"
        )),
        None => Err(format!(
            "the node names no controller where --controller names {controller}: a page built before \
             its started event named one runs the legacy controller"
        )),
    }
}

/// A time in seconds (`2`, `0.5`) as whole ms.
fn secs_ms(v: &str) -> Result<u64, String> {
    let s: f64 = v.parse().map_err(|e| format!("{v}: {e}"))?;
    if !s.is_finite() || s < 0.0 {
        return Err(format!("{v}: seconds, 0 or more"));
    }
    Ok((s * 1000.0).round() as u64)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    /// `--controller` names the node's swarm controller, the legacy one
    /// without it; a name ppspp's registry lacks is refused.
    #[test]
    fn controller_names_a_registered_controller() {
        let base = "--index 1 --topology /out/topology --web /web";
        assert_eq!(
            parse(words(base)).unwrap().controller,
            SwarmControllerKind::LEGACY
        );
        for name in strims_ppspp::swarm_controller::registry::names() {
            let a = parse(words(&format!("{base} --controller {name}"))).unwrap();
            assert_eq!(a.controller.name(), name);
        }
        let e = parse(words(&format!("{base} --controller bogus")))
            .err()
            .unwrap();
        assert!(
            e.starts_with("--controller: ") && e.contains("legacy"),
            "{e}"
        );
        assert!(parse(words(&format!("{base} --controller"))).is_err());
    }

    /// The node's `started` names the controller `--controller` does, or
    /// none under the legacy one; another name, or none under another
    /// controller, ends the run.
    #[test]
    fn a_node_runs_the_flags_controller() {
        let legacy = SwarmControllerKind::LEGACY;
        let other = SwarmControllerKind::unregistered("other");
        let started = |c: Option<&str>| match c {
            Some(c) => json!({"type": "started", "controller": c}),
            None => json!({"type": "started"}),
        };
        assert_eq!(runs_controller(&started(Some("legacy")), legacy), Ok(()));
        assert_eq!(runs_controller(&started(None), legacy), Ok(()));
        assert_eq!(runs_controller(&started(Some("other")), other), Ok(()));
        for (c, flag) in [
            (Some("other"), legacy),
            (Some("legacy"), other),
            (None, other),
        ] {
            assert!(runs_controller(&started(c), flag).is_err(), "{c:?} {flag}");
        }
        assert!(
            runs_controller(&started(None), other)
                .unwrap_err()
                .contains("names no controller")
        );
    }

    /// A drive that fails ends the run with its error while the page's
    /// lines go on; the lines' end and the deadline end it without one.
    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_drive_ends_the_run() {
        let lines = std::future::pending::<()>;
        let driving = std::future::pending::<String>;
        let hour = Duration::from_secs(3600);
        let failed = async { "the node didn't start".to_owned() };
        assert_eq!(
            run_until(lines(), failed, lines(), hour).await,
            Err("the node didn't start".to_owned())
        );
        assert_eq!(run_until(async {}, driving(), lines(), hour).await, Ok(()));
        assert_eq!(
            run_until(lines(), driving(), lines(), Duration::ZERO).await,
            Ok(())
        );
    }
}
