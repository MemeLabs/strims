// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The command line.

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use data_encoding::BASE64URL_NOPAD;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use strims_base::time::Duration;
use strims_node::app::{AppConfig, PsiMode};
use strims_node::codec::FfmpegConfig;
use strims_node::{CaptureConfig, WebRtcEndpointConfig};
use strims_svc::{
    BootstrapConfig, Config, DEFAULT_API_LISTEN, Db, ProfileLogin, ServerConfig, Service,
    TlsConfig, cli,
};
use strims_video::codec::ffmpeg::FfmpegSettings;
use strims_video::codec::{MAX_RENDITIONS, RenditionPlan};

pub(crate) const USAGE: &str = "\
usage: strims-svc (--db <path> | --db-memory) [options]
       strims-svc (call | methods | describe | decode | encode | profiles) ...
                                  (`strims-svc call --help` describes them)

Runs a profile's node, and serves the UI's frontend RPC, the node's
WebSocket links, its HLS streams and the bootstrap API on HTTP servers, or
HTTPS with a certificate. Its commands call that frontend API from the
command line, as the UI does, and manage a store's profiles.

options:
  --db <path>               the redb file holding the profiles' stores
  --db-memory               keep the stores in memory
  --server <name>=<host:port>[,cert=<path>,key=<path>]
                            an HTTP server; with cert and key, HTTPS with
                            the certificate chain in the cert PEM file, the
                            service's own first, and its key; repeatable
  --serve <service>[,<service>...]=<name>
                            the services server <name> serves, each served
                            by one server at most, and not at all if none:
                              api        the UI's frontend RPC (anyone who
                                         reaches it can make profiles and
                                         run the node: keep it private)
                              links      the node's WebSocket links
                              hls        HLS to players (HTTP/2 over TLS)
                              bootstrap  the bootstrap API, /api/v1/
                            Without --server and --serve, the API alone is
                            served on 127.0.0.1:8083
  --api-path <path>         the API's WebSocket path (default /api)
  --tcp-listen <host:port>  where the node accepts TCP links
  --public-ip <ip>          the address link URIs advertise for servers and
                            listeners on an unspecified address
  --public-hostname <host>  the host WebSocket link URIs advertise; over
                            TLS without it, the first of --public-ip and
                            the links' server's address the certificate
                            names, else the certificate's first name
  --ws-public-port <port>   the port WebSocket link URIs advertise
  --webrtc-listen <ip:port> take WebRTC links on a UDP socket at this
                            address; repeatable. Peers reach it at
                            --public-ip if that is of its family (a 1:1
                            NAT), else at this address, so an unspecified
                            one needs --public-ip. On a host with several
                            addresses of a family, bind the one peers reach
  --ice-server <url>        a stun: URL the node's WebRTC learns its public
                            address from, in place of the built-in ones;
                            repeatable; none for host candidates only
  --allow-insecure-ws       dial ws:// links, which TLS doesn't protect
  --tls-ca <path>           a PEM file of roots the node's wss:// dials and
                            HTTPS requests trust besides the public ones;
                            repeatable
  --max-peers <n>           the most peers the node takes, whatever the
                            profile's vnic settings allow
  --max-upload <bytes/s>    the most bytes per second the node uploads,
                            whatever the profile's vnic settings allow
  --label <name>            the node's host certificate subject
  --psi <inline|thread>     where PSI sessions compute: on the node's
                            thread, or on their own (default thread)
  --max-connections <n>     the most connections a server holds at once,
                            and requests the servers hold open, shared
                            fairly by source (an IPv4 address or IPv6 /48);
                            a newcomer past it pushes out the busiest
                            source's (default 1024)
  --max-connections-per-source <n>
                            the most of either from one source (default 64)
  --hls-public-url <url>    the http(s):// URL playlist URLs start with when
                            the HLS config sets no public address (default
                            http:// and the hls server's address; for an
                            unspecified address, the public IP or hostname
                            at its port; over TLS, https:// and the first
                            of those the certificate names, else its DNS
                            name)
  --hls-part-target <secs>  the most a low-latency HLS part lasts, from 0.1
                            to the 4 s segment target; 0 serves whole
                            segments alone (default 1)
  --hls-part-hold-back <secs>
                            how far behind live players of parts start, up
                            to 60; three part targets at least, a shorter
                            one raised to them (default 6)
  --ffmpeg <path>           the ffmpeg (7.1 or later, with libx264) the node
                            transcodes with: it turns HEVC and AV1 publishes
                            into the H.264 stream every viewer can play
  --renditions <list>       with --ffmpeg, the renditions made of every
                            stream below its shorter side, each another
                            swarm the node seeds: comma-separated
                            <side>p<fps>@<bitrate>, such as
                            720p60@3000k,480p30@1200k (default none)
  --ingress-sessions <n>    streams the RTMP ingress publishes at once, its
                            connections raised to as many (default 4)
  --ppspp-capture <dir>     capture the node's ppspp frames and scheduler
                            decisions into <dir> (`ppspp-capture` reads them)
  --ppspp-capture-max <MiB> the most a capture keeps, in its last 8 files
                            (default 1024)
  --profile <name>          sign this profile in and run its node from the
                            start, without a UI (with
                            --profile-password-file)
  --profile-password-file <path>
                            the file holding the profile's password; a
                            trailing newline isn't part of it
  --device <name>           the name the profile's record of this device
                            carries, set as the profile's node starts
  --bootstrap-ws-url <url>  with bootstrap served, the ws:// or wss:// URL
                            the links' server is reached at, which the
                            bootstrap API's invitations dial with the
                            profile's key appended; browsers dial only
                            wss://: a links server with a certificate, or a
                            TLS proxy. The API serves the profile whose
                            node runs (--profile, or the first API
                            sign-in); 503 until one runs
  --bootstrap-network <key> serve the bootstrap API for this network alone,
                            its key in unpadded URL-safe base64, one the
                            profile owns (a device of it holds the
                            network's CA); repeatable. Without it, the API
                            serves every network the profile owns
  --help                    print this

A relay serves the API only on a private address:
  --server control=10.0.0.5:8083 --serve api=control
  --server public=[::]:443,cert=/tls/tls.crt,key=/tls/tls.key
  --serve links,hls,bootstrap=public
A dev machine may serve them all on one:
  --server dev=127.0.0.1:8083 --serve api,links,hls,bootstrap=dev

Players accept a certificate that chains to a root their device trusts
and names the playlist URL's host. A DNS name's certificate from a public
CA plays everywhere, on AirPlay and Cast receivers too: ACME's DNS-01
challenge (certbot, lego, acme.sh) issues one for a name a public DNS
record points at a LAN address. The service checks both files each minute
and serves a renewal without a restart.

The log level comes from RUST_LOG (default info).";

/// What the command line asks for.
pub(crate) enum Command {
    Run(Box<Config>),
    Help,
    /// A subcommand ([`strims_svc::cli`]).
    Cli(cli::Command),
}

/// The renditions `--renditions` lists: `<side>p<fps>@<bitrate>`, the
/// bitrate in bits a second, or thousands of them with `k`, or millions
/// with `M`.
fn ladder(list: &str) -> Result<Vec<RenditionPlan>, String> {
    let bad =
        |r: &str| format!("--renditions takes <side>p<fps>@<bitrate>, such as 480p30@1200k: {r}");
    let rungs = list
        .split(',')
        .map(|r| {
            let (size, bitrate) = r.split_once('@').ok_or_else(|| bad(r))?;
            let (side, fps) = size.split_once('p').ok_or_else(|| bad(r))?;
            let (digits, scale) = match bitrate.strip_suffix(['k', 'K']) {
                Some(d) => (d, 1_000),
                None => match bitrate.strip_suffix('M') {
                    Some(d) => (d, 1_000_000),
                    None => (bitrate, 1),
                },
            };
            let plan = RenditionPlan {
                short_side: side.parse().map_err(|_| bad(r))?,
                max_frame_rate: fps.parse().map_err(|_| bad(r))?,
                bitrate: digits
                    .parse::<u64>()
                    .ok()
                    .and_then(|d| d.checked_mul(scale))
                    .ok_or_else(|| bad(r))?,
            };
            if plan.short_side == 0 || plan.max_frame_rate == 0 || plan.bitrate == 0 {
                return Err(bad(r));
            }
            Ok(plan)
        })
        .collect::<Result<Vec<_>, String>>()?;
    if rungs.len() >= MAX_RENDITIONS {
        return Err(format!(
            "--renditions lists at most {} renditions",
            MAX_RENDITIONS - 1
        ));
    }
    Ok(rungs)
}

/// Parses the arguments after the program name. Flags take their value as
/// the next argument or after `=`.
pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter().peekable();
    if let Some(command) = args.next_if(|a| cli::is_subcommand(a)) {
        return cli::parse(&command, args).map(Command::Cli);
    }
    let mut config = Config::default();
    let mut db = None;
    let mut capture_dir = None;
    let mut capture_max = None;
    let mut servers: Vec<(String, ServerConfig)> = Vec::new();
    let mut serves: Vec<(Vec<Service>, String)> = Vec::new();
    let mut tls_ca = Vec::new();
    let mut profile = None;
    let mut password_file = None;
    let mut device = None;
    let mut bootstrap_networks = Vec::new();
    let mut bootstrap_ws_url = None;
    let mut webrtc_listen = Vec::new();
    let mut ice_servers = Vec::new();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_owned(), Some(v.to_owned())),
            None => (arg, None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        let app = &mut config.app;
        match flag.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--db" => db = Some(Db::File(PathBuf::from(value()?))),
            "--db-memory" => db = Some(Db::Memory),
            "--server" => {
                let (name, server) = server(&value()?)?;
                if servers.iter().any(|(n, _)| *n == name) {
                    return Err(format!("--server {name} is named twice"));
                }
                servers.push((name, server));
            }
            "--serve" => serves.push(serve(&value()?)?),
            "--api-path" => {
                let path = value()?;
                if !path.starts_with('/') {
                    return Err(format!("--api-path must start with /: {path}"));
                }
                config.api_path = path;
            }
            "--tcp-listen" => app.tcp_listen = Some(value()?),
            "--public-ip" => app.public_ip = Some(number::<IpAddr>(&flag, &value()?)?),
            "--public-hostname" => app.ws_public_hostname = value()?,
            "--ws-public-port" => app.ws_public_port = number(&flag, &value()?)?,
            "--webrtc-listen" => webrtc_listen.push(number::<SocketAddr>(&flag, &value()?)?),
            "--ice-server" => ice_servers.push(value()?),
            "--allow-insecure-ws" => app.allow_insecure_ws = true,
            "--max-peers" => app.max_peers = Some(positive(&flag, &value()?)?),
            "--max-upload" => app.max_upload = Some(positive(&flag, &value()?)?),
            "--label" => app.label = value()?,
            "--psi" => {
                app.psi = match value()?.as_str() {
                    "inline" => PsiMode::Inline,
                    "thread" => PsiMode::Thread,
                    v => return Err(format!("--psi must be inline or thread: {v}")),
                }
            }
            "--max-connections" => config.max_connections = positive(&flag, &value()?)?,
            "--max-connections-per-source" => {
                config.max_connections_per_source = positive(&flag, &value()?)?;
            }
            "--hls-public-url" => {
                let url = value()?;
                if !is_http_url(&url) {
                    return Err(format!(
                        "--hls-public-url must start with http(s)://: {url}"
                    ));
                }
                app.video.hls.base_url = url;
            }
            "--hls-part-target" => {
                let v = value()?;
                let secs: f64 = number(&flag, &v)?;
                if !(secs == 0.0 || (0.1..=4.0).contains(&secs)) {
                    return Err(format!("--hls-part-target must be 0 or 0.1 to 4: {v}"));
                }
                app.video.hls.part_target = Duration::from_secs_f64(secs);
            }
            "--hls-part-hold-back" => {
                let v = value()?;
                let secs: f64 = number(&flag, &v)?;
                if !(secs > 0.0 && secs <= 60.0) {
                    return Err(format!(
                        "--hls-part-hold-back must be over 0 and at most 60: {v}"
                    ));
                }
                app.video.hls.part_hold_back = Duration::from_secs_f64(secs);
            }
            "--tls-ca" => tls_ca.push(PathBuf::from(value()?)),
            "--ffmpeg" => {
                app.ffmpeg = Some(FfmpegConfig {
                    program: PathBuf::from(value()?),
                    settings: FfmpegSettings::default(),
                })
            }
            "--renditions" => app.video.ingress.transcode.ladder = ladder(&value()?)?,
            "--ingress-sessions" => {
                let n: usize = positive(&flag, &value()?)?;
                app.video.ingress.max_sessions = n;
                app.video.ingress.max_connections = app.video.ingress.max_connections.max(n);
            }
            "--ppspp-capture" => capture_dir = Some(PathBuf::from(value()?)),
            "--ppspp-capture-max" => capture_max = Some(positive::<u64>(&flag, &value()?)?),
            "--profile" => profile = Some(value()?),
            "--profile-password-file" => password_file = Some(PathBuf::from(value()?)),
            "--device" => device = Some(value()?),
            "--bootstrap-network" => {
                let v = value()?;
                match BASE64URL_NOPAD.decode(v.as_bytes()) {
                    Ok(key) if key.len() == NETWORK_KEY_LEN => bootstrap_networks.push(key),
                    _ => {
                        return Err(format!(
                            "--bootstrap-network takes a network key in unpadded URL-safe base64: {v}"
                        ));
                    }
                }
            }
            "--bootstrap-ws-url" => {
                let url = value()?;
                if !is_ws_url(&url) {
                    return Err(format!(
                        "--bootstrap-ws-url must start with ws(s)://: {url}"
                    ));
                }
                bootstrap_ws_url = Some(url);
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    config.db = db.ok_or("pass --db <path> or --db-memory")?;
    webrtc(&mut config.app, &webrtc_listen, ice_servers)?;
    match (capture_dir, capture_max) {
        (Some(dir), max) => {
            config.app.ppspp_capture = Some(CaptureConfig {
                dir,
                max_bytes: max.unwrap_or(DEFAULT_CAPTURE_MIB).saturating_mul(1 << 20),
                tap: true,
            });
        }
        (None, Some(_)) => return Err("--ppspp-capture-max needs --ppspp-capture".to_owned()),
        (None, None) => {}
    }
    if servers.is_empty() && serves.is_empty() {
        servers.push((
            "api".to_owned(),
            ServerConfig::new(DEFAULT_API_LISTEN, BTreeSet::new()),
        ));
        serves.push((vec![Service::Api], "api".to_owned()));
    }
    for (services, name) in serves {
        let Some((_, server)) = servers.iter_mut().find(|(n, _)| *n == name) else {
            return Err(format!("--serve names no --server {name}"));
        };
        for service in services {
            server.services.insert(service);
        }
    }
    for service in Service::ALL {
        let serving = servers
            .iter()
            .filter(|(_, s)| s.services.contains(&service));
        if serving.count() > 1 {
            return Err(format!("--serve: {service} is served by two servers"));
        }
    }
    if let Some((name, _)) = servers.iter().find(|(_, s)| s.services.is_empty()) {
        return Err(format!(
            "--server {name} serves nothing: give it --serve <services>={name}"
        ));
    }
    config.servers = servers.into_iter().map(|(_, s)| s).collect();
    let served = |service| config.servers.iter().any(|s| s.services.contains(&service));
    if !served(Service::Hls) && !config.app.video.hls.base_url.is_empty() {
        return Err("--hls-public-url needs hls served (--serve hls=<server>)".to_owned());
    }
    config.profile = match (profile, password_file) {
        (Some(name), Some(path)) => {
            let password = std::fs::read_to_string(&path)
                .map_err(|e| format!("--profile-password-file {}: {e}", path.display()))?;
            Some(ProfileLogin {
                name,
                password: without_newline(password),
            })
        }
        (None, None) => None,
        _ => return Err("--profile and --profile-password-file go together".to_owned()),
    };
    if !served(Service::Api) && config.profile.is_none() {
        return Err(
            "nothing would start a node: serve the api (--serve api=<server>) or pass --profile"
                .to_owned(),
        );
    }
    config.device = device;
    config.bootstrap = match bootstrap_ws_url {
        None if served(Service::Bootstrap) => {
            return Err("--serve bootstrap needs --bootstrap-ws-url".to_owned());
        }
        None if bootstrap_networks.is_empty() => None,
        None => return Err("--bootstrap-network needs --bootstrap-ws-url".to_owned()),
        Some(_) if !served(Service::Bootstrap) => {
            return Err(
                "--bootstrap-ws-url needs bootstrap served (--serve bootstrap=<server>)".to_owned(),
            );
        }
        Some(ws_url) => Some(BootstrapConfig {
            networks: bootstrap_networks,
            ws_url,
        }),
    };
    for path in tls_ca {
        let roots = CertificateDer::pem_file_iter(&path)
            .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
            .map_err(|e| format!("--tls-ca {}: {e}", path.display()))?;
        if roots.is_empty() {
            return Err(format!("--tls-ca {} holds no certificate", path.display()));
        }
        config.app.tls_roots.extend(roots);
    }
    Ok(Command::Run(Box::new(config)))
}

/// Turns on WebRTC on `listen`, with `--ice-server`'s URLs. Each address
/// must bind beside the others and advertise a host candidate ICE takes.
fn webrtc(
    app: &mut AppConfig,
    listen: &[SocketAddr],
    ice_servers: Vec<String>,
) -> Result<(), String> {
    let mut sockets: Vec<(SocketAddr, SocketAddr)> = Vec::new();
    for &addr in listen {
        let advertised = webrtc_candidate(addr, app.public_ip)?;
        for &(other, other_advertised) in &sockets {
            if binds_over(other, addr) || binds_over(addr, other) {
                return Err(format!(
                    "--webrtc-listen {other} and {addr} can't both bind their port"
                ));
            }
            if addr.port() != 0 && advertised == other_advertised {
                return Err(format!(
                    "--webrtc-listen {other} and {addr} both advertise {advertised}"
                ));
            }
        }
        sockets.push((addr, advertised));
    }
    if listen.is_empty() {
        if !ice_servers.is_empty() {
            return Err("--ice-server needs --webrtc-listen".to_owned());
        }
        return Ok(());
    }
    app.webrtc.enabled = true;
    app.webrtc.listen = listen.iter().map(ToString::to_string).collect();
    if ice_servers.is_empty() {
        return Ok(());
    }
    if ice_servers.iter().any(|u| u == "none") {
        if ice_servers.len() > 1 {
            return Err("--ice-server none goes alone".to_owned());
        }
        app.webrtc.endpoint.ice_servers = Some(Vec::new());
        return Ok(());
    }
    for url in &ice_servers {
        let one = WebRtcEndpointConfig {
            ice_servers: Some(vec![url.clone()]),
            ..WebRtcEndpointConfig::default()
        };
        if one.stun_servers().is_empty() {
            return Err(format!(
                "--ice-server takes a stun:<host>[:<port>] URL or none: {url}"
            ));
        }
    }
    app.webrtc.endpoint.ice_servers = Some(ice_servers);
    Ok(())
}

/// The address the host candidates of a WebRTC socket on `addr` advertise:
/// `public_ip` when it is of `addr`'s family (a 1:1 NAT), else `addr`.
fn webrtc_candidate(addr: SocketAddr, public_ip: Option<IpAddr>) -> Result<SocketAddr, String> {
    let ip = addr.ip();
    if let IpAddr::V6(v6) = ip
        && let Some(v4) = v6.to_ipv4_mapped()
    {
        return Err(format!(
            "--webrtc-listen {addr}: give the IPv4 address, {v4}"
        ));
    }
    let public = public_ip.filter(|p| p.is_ipv4() == ip.is_ipv4());
    match public {
        None if ip.is_unspecified() => {
            return Err(format!(
                "--webrtc-listen {addr} is unspecified: give a concrete ip, or --public-ip of its family"
            ));
        }
        Some(_) if ip.is_loopback() => {
            return Err(format!(
                "--webrtc-listen {addr} is loopback, which traffic to --public-ip never reaches"
            ));
        }
        _ => {}
    }
    if !ip.is_unspecified() && !candidate_ip(ip) {
        return Err(format!(
            "--webrtc-listen {addr}: ICE takes no link-local, multicast or broadcast address"
        ));
    }
    if let Some(p) = public
        && !candidate_ip(p)
    {
        return Err(format!(
            "--public-ip {p} can't be a WebRTC host candidate's address"
        ));
    }
    Ok(SocketAddr::new(public.unwrap_or(ip), addr.port()))
}

/// Whether ICE takes `ip` as a host candidate's: the `is` crate's rule, and
/// no IPv6 link-local address, whose scope a candidate can't carry, nor an
/// IPv4-mapped one, which pairs with no IPv4 peer.
fn candidate_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_unspecified() || v.is_link_local() || v.is_broadcast() || v.is_multicast())
        }
        IpAddr::V6(v) => {
            !(v.is_unspecified()
                || v.is_unicast_link_local()
                || v.is_multicast()
                || v.to_ipv4_mapped().is_some())
        }
    }
}

/// Whether a socket on `wild` takes `other`'s port from it: one port, not
/// 0, and one address, or `wild` unspecified and of `other`'s family. `[::]`
/// is of both, as Linux binds it dual-stack.
fn binds_over(wild: SocketAddr, other: SocketAddr) -> bool {
    let takes = wild.ip() == other.ip()
        || (wild.ip().is_unspecified() && (wild.is_ipv6() || other.is_ipv4()));
    wild.port() != 0 && wild.port() == other.port() && takes
}

/// A `--server` value: `<name>=<host:port>[,cert=<path>,key=<path>]`.
fn server(v: &str) -> Result<(String, ServerConfig), String> {
    let bad = || format!("--server takes <name>=<host:port>[,cert=<path>,key=<path>]: {v}");
    let (name, rest) = v.split_once('=').ok_or_else(bad)?;
    let mut parts = rest.split(',');
    let listen = parts.next().unwrap_or_default();
    if name.is_empty() || listen.is_empty() {
        return Err(bad());
    }
    let (mut cert, mut key) = (None, None);
    for part in parts {
        match part.split_once('=') {
            Some(("cert", c)) if cert.is_none() && !c.is_empty() => cert = Some(PathBuf::from(c)),
            Some(("key", k)) if key.is_none() && !k.is_empty() => key = Some(PathBuf::from(k)),
            _ => return Err(bad()),
        }
    }
    let tls = match (cert, key) {
        (Some(cert), Some(key)) => Some(TlsConfig::new(cert, key)),
        (None, None) => None,
        _ => return Err(format!("--server {name}: cert and key go together")),
    };
    let server = ServerConfig {
        tls,
        ..ServerConfig::new(listen, [])
    };
    Ok((name.to_owned(), server))
}

/// A `--serve` value: `<service>[,<service>...]=<server name>`.
fn serve(v: &str) -> Result<(Vec<Service>, String), String> {
    let Some((list, name)) = v
        .split_once('=')
        .filter(|(l, n)| !l.is_empty() && !n.is_empty())
    else {
        return Err(format!(
            "--serve takes <service>[,<service>...]=<server>: {v}"
        ));
    };
    let services = list
        .split(',')
        .map(|s| {
            Service::from_name(s)
                .ok_or_else(|| format!("--serve: no service {s} (api, links, hls or bootstrap)"))
        })
        .collect::<Result<_, _>>()?;
    Ok((services, name.to_owned()))
}

/// What a ppspp capture keeps without `--ppspp-capture-max`, in MiB.
const DEFAULT_CAPTURE_MIB: u64 = 1024;

/// The bytes of a network key.
const NETWORK_KEY_LEN: usize = 32;

/// `s` without one trailing newline, `\n` or `\r\n`.
fn without_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

/// Whether `url` is `ws://` or `wss://`, in any case, and more.
fn is_ws_url(url: &str) -> bool {
    ["ws://", "wss://"].iter().any(|scheme| {
        url.len() > scheme.len()
            && url
                .get(..scheme.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
    })
}

fn number<T: std::str::FromStr>(flag: &str, v: &str) -> Result<T, String> {
    v.parse().map_err(|_| format!("{flag}: invalid value {v}"))
}

/// `v` as a number other than 0, since a vnic limit of 0 is unlimited.
fn positive<T: std::str::FromStr + Default + PartialEq>(flag: &str, v: &str) -> Result<T, String> {
    let n = number(flag, v)?;
    if n == T::default() {
        return Err(format!("{flag} must be at least 1"));
    }
    Ok(n)
}

/// Whether `url` is `http://` or `https://`, in any case, and more.
fn is_http_url(url: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        url.len() > scheme.len()
            && url
                .get(..scheme.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn run(args: &[&str]) -> Result<Config, String> {
        match parse(args.iter().map(|a| (*a).to_owned()))? {
            Command::Run(c) => Ok(*c),
            Command::Help => panic!("help"),
            Command::Cli(c) => panic!("a subcommand: {c:?}"),
        }
    }

    #[test]
    fn a_first_argument_naming_a_subcommand_starts_it() {
        let parsed = parse(["methods".to_owned(), "network".to_owned()]).unwrap();
        assert!(matches!(
            parsed,
            Command::Cli(cli::Command::Methods { filter: Some(f) }) if f == "network"
        ));
        // anywhere else, it's an unknown argument
        assert!(run(&["--db-memory", "methods"]).is_err());
    }

    #[test]
    fn flags_take_values_after_a_space_or_an_equals_sign() {
        let c = run(&[
            "--db=/tmp/a.redb",
            "--server",
            "control=0.0.0.0:9000",
            "--server=public=[::]:443,cert=/etc/strims/fullchain.pem,key=/etc/strims/privkey.pem",
            "--serve",
            "api=control",
            "--serve=links,hls,bootstrap=public",
            "--api-path=/manage",
            "--tcp-listen",
            "0.0.0.0:9001",
            "--public-ip",
            "10.0.0.1",
            "--public-hostname=node.example",
            "--ws-public-port",
            "443",
            "--webrtc-listen",
            "0.0.0.0:9002",
            "--webrtc-listen=[2001:db8::1]:9002",
            "--ice-server=stun:stun.example:3478",
            "--allow-insecure-ws",
            "--max-peers=4",
            "--max-upload",
            "1000000",
            "--label",
            "a",
            "--psi=inline",
            "--max-connections",
            "8",
            "--max-connections-per-source=2",
            "--hls-public-url=https://media.example",
            "--hls-part-target=0.5",
            "--hls-part-hold-back",
            "4.5",
            "--bootstrap-ws-url=wss://node.example",
            "--ppspp-capture",
            "/tmp/cap",
            "--ppspp-capture-max=16",
            "--ffmpeg=/opt/ffmpeg/bin/ffmpeg",
        ])
        .unwrap();
        assert_eq!(
            c.servers,
            [
                ServerConfig::new("0.0.0.0:9000", [Service::Api]),
                ServerConfig {
                    tls: Some(TlsConfig::new(
                        "/etc/strims/fullchain.pem",
                        "/etc/strims/privkey.pem"
                    )),
                    ..ServerConfig::new(
                        "[::]:443",
                        [Service::Links, Service::Hls, Service::Bootstrap]
                    )
                },
            ]
        );
        assert!(c.app.video.ingress.transcode.ladder.is_empty());
        let ffmpeg = c.app.ffmpeg.as_ref().unwrap();
        assert_eq!(ffmpeg.program.to_str(), Some("/opt/ffmpeg/bin/ffmpeg"));
        assert_eq!(ffmpeg.settings, FfmpegSettings::default());
        assert!(matches!(&c.db, Db::File(p) if p.to_str() == Some("/tmp/a.redb")));
        assert_eq!(c.api_path, "/manage");
        assert_eq!(c.app.tcp_listen.as_deref(), Some("0.0.0.0:9001"));
        assert_eq!(c.app.ws_listen, None);
        assert_eq!(c.app.public_ip, Some("10.0.0.1".parse().unwrap()));
        assert_eq!(c.app.ws_public_hostname, "node.example");
        assert_eq!(c.app.ws_public_port, 443);
        assert!(c.app.webrtc.enabled);
        assert_eq!(c.app.webrtc.listen, ["0.0.0.0:9002", "[2001:db8::1]:9002"]);
        assert_eq!(
            c.app.webrtc.endpoint.ice_servers,
            Some(vec!["stun:stun.example:3478".to_owned()])
        );
        assert!(c.app.allow_insecure_ws);
        assert_eq!(c.app.max_peers, Some(4));
        assert_eq!(c.app.max_upload, Some(1_000_000));
        assert_eq!(c.app.label, "a");
        assert_eq!(c.app.psi, PsiMode::Inline);
        assert_eq!(c.max_connections, 8);
        assert_eq!(c.max_connections_per_source, 2);
        assert_eq!(c.app.video.hls.base_url, "https://media.example");
        assert_eq!(c.app.video.hls.part_target, Duration::from_millis(500));
        assert_eq!(c.app.video.hls.part_hold_back, Duration::from_millis(4500));
        assert_eq!(
            c.app.ppspp_capture,
            Some(CaptureConfig {
                dir: "/tmp/cap".into(),
                max_bytes: 16 << 20,
                tap: true,
            })
        );
        let c = run(&["--db-memory", "--ppspp-capture=/tmp/cap"]).unwrap();
        assert_eq!(
            c.app.ppspp_capture.map(|c| c.max_bytes),
            Some(DEFAULT_CAPTURE_MIB << 20)
        );
    }

    #[test]
    fn defaults_hold_without_flags() {
        let c = run(&["--db-memory"]).unwrap();
        assert!(matches!(c.db, Db::Memory));
        assert_eq!(
            c.servers,
            [ServerConfig::new("127.0.0.1:8083", [Service::Api])]
        );
        assert_eq!(c.api_path, "/api");
        assert_eq!(c.app.tcp_listen, None);
        assert!(!c.app.webrtc.enabled);
        assert_eq!(c.app.webrtc.endpoint.ice_servers, None);
        assert!(!c.app.allow_insecure_ws);
        assert_eq!(c.app.max_peers, None);
        assert_eq!(c.app.max_upload, None);
        assert_eq!(c.app.psi, PsiMode::Thread);
        assert_eq!(c.app.video.hls.base_url, "");
        assert_eq!(c.app.video.hls.part_target, Duration::from_secs(1));
        assert_eq!(c.app.video.hls.part_hold_back, Duration::from_secs(6));
        assert_eq!(c.app.ppspp_capture, None);
        assert_eq!(c.max_connections, strims_svc::DEFAULT_MAX_CONNECTIONS);
        assert_eq!(c.max_connections_per_source, strims_svc::DEFAULT_PER_SOURCE);
        let off = run(&["--db-memory", "--hls-part-target", "0"]).unwrap();
        assert_eq!(off.app.video.hls.part_target, Duration::ZERO);
        for bad in ["0.05", "5", "-1", "x"] {
            let err = run(&["--db-memory", "--hls-part-target", bad])
                .err()
                .unwrap();
            assert!(err.contains("--hls-part-target"), "{bad}: {err}");
        }
        for bad in ["0", "61", "-1", "x"] {
            let err = run(&["--db-memory", "--hls-part-hold-back", bad])
                .err()
                .unwrap();
            assert!(err.contains("--hls-part-hold-back"), "{bad}: {err}");
        }
        let c = run(&["--db-memory", "--server=s=:0,cert=c,key=k", "--serve=api=s"]).unwrap();
        let tls = c.servers.first().and_then(|s| s.tls.as_ref()).unwrap();
        assert_eq!(tls.reload_interval, strims_svc::DEFAULT_TLS_RELOAD_INTERVAL);
        assert!(c.app.tls_roots.is_empty());
    }

    #[test]
    fn webrtc_flags_need_reachable_addresses_and_stun_urls() {
        let c = run(&["--db-memory", "--webrtc-listen=127.0.0.1:0"]).unwrap();
        assert!(c.app.webrtc.enabled);
        assert_eq!(c.app.webrtc.listen, ["127.0.0.1:0"]);
        assert_eq!(c.app.webrtc.endpoint.ice_servers, None);
        let none = run(&[
            "--db-memory",
            "--webrtc-listen=127.0.0.1:0",
            "--ice-server=none",
        ])
        .unwrap();
        assert_eq!(none.app.webrtc.endpoint.ice_servers, Some(vec![]));
        let v6 = run(&[
            "--db-memory",
            "--webrtc-listen=[::]:0",
            "--public-ip=2001:db8::1",
        ])
        .unwrap();
        assert_eq!(v6.app.webrtc.listen, ["[::]:0"]);
        for good in [
            &["--webrtc-listen=127.0.0.1:0", "--webrtc-listen=127.0.0.1:0"][..],
            &["--webrtc-listen=10.0.0.2:9", "--webrtc-listen=10.0.0.3:9"],
            &[
                "--webrtc-listen=0.0.0.0:9",
                "--webrtc-listen=[2001:db8::2]:9",
                "--public-ip=10.0.0.1",
            ],
        ] {
            let args: Vec<&str> = ["--db-memory"]
                .into_iter()
                .chain(good.iter().copied())
                .collect();
            assert!(run(&args).is_ok(), "{good:?}");
        }

        for (bad, needle) in [
            (&["--webrtc-listen=localhost:0"][..], "--webrtc-listen"),
            (&["--webrtc-listen=0.0.0.0:0"], "unspecified"),
            (
                &["--webrtc-listen=[::]:0", "--public-ip=10.0.0.1"],
                "unspecified",
            ),
            (&["--webrtc-listen=[::ffff:10.0.0.2]:0"], "10.0.0.2"),
            (&["--webrtc-listen=169.254.1.1:0"], "link-local"),
            (&["--webrtc-listen=[fe80::1%2]:0"], "link-local"),
            (&["--webrtc-listen=224.0.0.1:0"], "link-local"),
            (
                &["--webrtc-listen=127.0.0.1:0", "--public-ip=10.0.0.1"],
                "loopback",
            ),
            (
                &["--webrtc-listen=0.0.0.0:0", "--public-ip=0.0.0.0"],
                "--public-ip 0.0.0.0",
            ),
            (
                &["--webrtc-listen=127.0.0.1:9", "--webrtc-listen=127.0.0.1:9"],
                "can't both bind",
            ),
            (
                &[
                    "--webrtc-listen=[::]:9",
                    "--webrtc-listen=127.0.0.1:9",
                    "--public-ip=2001:db8::1",
                ],
                "can't both bind",
            ),
            (
                &[
                    "--webrtc-listen=0.0.0.0:9",
                    "--webrtc-listen=10.0.0.2:9",
                    "--public-ip=10.0.0.1",
                ],
                "can't both bind",
            ),
            (
                &[
                    "--webrtc-listen=10.0.0.2:9",
                    "--webrtc-listen=10.0.0.3:9",
                    "--public-ip=10.0.0.1",
                ],
                "both advertise 10.0.0.1:9",
            ),
            (&["--ice-server=stun:a"], "needs --webrtc-listen"),
            (
                &["--webrtc-listen=127.0.0.1:0", "--ice-server=turn:a:3478"],
                "stun:",
            ),
            (
                &["--webrtc-listen=127.0.0.1:0", "--ice-server=stun:"],
                "stun:",
            ),
            (
                &[
                    "--webrtc-listen=127.0.0.1:0",
                    "--ice-server=none",
                    "--ice-server=stun:a",
                ],
                "alone",
            ),
        ] {
            let args: Vec<&str> = ["--db-memory"]
                .into_iter()
                .chain(bad.iter().copied())
                .collect();
            let err = run(&args).err().unwrap();
            assert!(err.contains(needle), "{bad:?}: {err}");
        }
    }

    #[test]
    fn servers_serve_what_their_serves_name() {
        let dev = run(&[
            "--db-memory",
            "--server=dev=127.0.0.1:8083",
            "--serve=api,links,hls,bootstrap=dev",
            "--bootstrap-ws-url=wss://n",
        ])
        .unwrap();
        assert_eq!(
            dev.servers,
            [ServerConfig::new("127.0.0.1:8083", Service::ALL)]
        );
        // A service named twice for one server is served once.
        let twice = run(&[
            "--db-memory",
            "--server=a=:0",
            "--serve=api=a",
            "--serve=api,hls=a",
        ])
        .unwrap();
        assert_eq!(
            twice.servers,
            [ServerConfig::new(":0", [Service::Api, Service::Hls])]
        );
    }

    #[test]
    fn tls_ca_files_add_their_roots() {
        let dir = std::env::temp_dir().join(format!("strims-svc-args-ca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pem = |name: &str| {
            let key = rcgen::generate_simple_self_signed(vec![name.to_owned()]).unwrap();
            let b64 = data_encoding::BASE64.encode(key.cert.der());
            let path = dir.join(format!("{name}.pem"));
            let pem = format!("-----BEGIN CERTIFICATE-----\n{b64}\n-----END CERTIFICATE-----\n");
            std::fs::write(&path, pem).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let (a, b) = (pem("a.example"), pem("b.example"));
        let c = run(&["--db-memory", "--tls-ca", &a, &format!("--tls-ca={b}")]).unwrap();
        assert_eq!(c.app.tls_roots.len(), 2);
        let empty = dir.join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        let e = run(&["--db-memory", "--tls-ca", empty.to_str().unwrap()]);
        assert!(e.err().unwrap().contains("no certificate"));
        let missing = dir.join("missing.pem");
        let e = run(&["--db-memory", "--tls-ca", missing.to_str().unwrap()]);
        assert!(e.err().unwrap().contains("--tls-ca"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ingress_sessions_raise_the_publishing_cap_and_its_connections() {
        let c = run(&["--db-memory", "--ingress-sessions", "16"]).unwrap();
        assert_eq!(c.app.video.ingress.max_sessions, 16);
        assert_eq!(c.app.video.ingress.max_connections, 16);
        let c = run(&["--db-memory", "--ingress-sessions", "2"]).unwrap();
        assert_eq!(c.app.video.ingress.max_sessions, 2);
        assert_eq!(
            c.app.video.ingress.max_connections,
            strims_video::IngressSettings::default().max_connections
        );
        assert!(run(&["--db-memory", "--ingress-sessions", "0"]).is_err());
    }

    #[test]
    fn renditions_list_their_sides_rates_and_bitrates() {
        let c = run(&[
            "--db-memory",
            "--renditions",
            "720p60@3M,480p30@1200k,240p15@250000",
        ])
        .unwrap();
        let rung = |short_side, max_frame_rate, bitrate| RenditionPlan {
            short_side,
            max_frame_rate,
            bitrate,
        };
        assert_eq!(
            c.app.video.ingress.transcode.ladder,
            [
                rung(720, 60, 3_000_000),
                rung(480, 30, 1_200_000),
                rung(240, 15, 250_000)
            ]
        );
        for bad in [
            "720p60",
            "720@3M",
            "p30@1M",
            "720p0@1M",
            "720p30@",
            "720p30@1G",
            "x",
        ] {
            let e = run(&["--db-memory", "--renditions", bad]).err().unwrap();
            assert!(e.contains("<side>p<fps>@<bitrate>"), "{bad}: {e}");
        }
        let eight = ["240p30@1M"; MAX_RENDITIONS].join(",");
        let e = run(&["--db-memory", "--renditions", &eight]).err().unwrap();
        assert!(e.contains("at most 7"), "{e}");
    }

    #[test]
    fn a_headless_profile_and_its_bootstrap_api_take_their_flags() {
        let dir = std::env::temp_dir().join(format!("strims-svc-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let password = dir.join("password");
        std::fs::write(&password, "s3cret\r\n").unwrap();
        let pw = format!("--profile-password-file={}", password.display());
        let net = BASE64URL_NOPAD.encode(&[7; 32]);
        let other = BASE64URL_NOPAD.encode(&[8; 32]);
        let c = run(&[
            "--db-memory",
            "--server=public=127.0.0.1:8084",
            "--serve=links,hls,bootstrap=public",
            "--profile",
            "owner",
            &pw,
            "--device=relay 1",
            "--bootstrap-network",
            &net,
            &format!("--bootstrap-network={other}"),
            "--bootstrap-ws-url=wss://node.example/",
        ])
        .unwrap();
        // A headless profile needs no API.
        assert_eq!(
            c.servers,
            [ServerConfig::new(
                "127.0.0.1:8084",
                [Service::Links, Service::Hls, Service::Bootstrap]
            )]
        );
        assert_eq!(c.device.as_deref(), Some("relay 1"));
        let login = c.profile.unwrap();
        assert_eq!(
            (login.name.as_str(), login.password.as_str()),
            ("owner", "s3cret")
        );
        assert!(!format!("{login:?}").contains("s3cret"));
        assert_eq!(
            c.bootstrap,
            Some(BootstrapConfig {
                networks: vec![vec![7; 32], vec![8; 32]],
                ws_url: "wss://node.example/".into(),
            })
        );

        let bad = |args: &[&str], want: &str| {
            let mut all = vec!["--db-memory"];
            all.extend_from_slice(args);
            let e = run(&all).err().unwrap();
            assert!(e.contains(want), "{args:?}: {e}");
        };
        let ws = "--bootstrap-ws-url=wss://n";
        let with_net = format!("--bootstrap-network={net}");
        let (server, bootstrap) = ("--server=a=:0", "--serve=api,bootstrap=a");
        bad(&["--profile=owner"], "go together");
        bad(&[&pw], "go together");
        bad(
            &["--profile=owner", "--profile-password-file=/nonexistent/pw"],
            "/nonexistent/pw",
        );
        bad(
            &[server, "--serve=api=a", "--profile=owner", &pw, &with_net],
            "--bootstrap-ws-url",
        );
        bad(&[ws], "--bootstrap-ws-url needs bootstrap served");
        bad(
            &["--profile=owner", &pw, &with_net, ws],
            "--bootstrap-ws-url needs bootstrap served",
        );
        bad(
            &[server, bootstrap],
            "--serve bootstrap needs --bootstrap-ws-url",
        );

        // Without a profile or a network named, it serves the profile
        // signed in later, and every network it owns.
        let c = run(&["--db-memory", server, bootstrap, ws]).unwrap();
        assert!(c.profile.is_none());
        assert_eq!(c.device, None);
        assert_eq!(
            c.bootstrap,
            Some(BootstrapConfig {
                networks: vec![],
                ws_url: "wss://n".into(),
            })
        );
        bad(&["--bootstrap-ws-url=https://n"], "ws(s)://");
        bad(&["--bootstrap-network=AAAA"], "base64");
        bad(&[&format!("--bootstrap-network={net}=")], "base64");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_command_lines_are_refused() {
        assert!(run(&[]).err().unwrap().contains("--db"));
        assert!(run(&["--db-memory", "--max-peers", "x"]).is_err());
        assert!(run(&["--db-memory", "--max-upload=-1"]).is_err());
        for flag in [
            "--max-peers",
            "--max-upload",
            "--max-connections",
            "--max-connections-per-source",
        ] {
            let zero = run(&["--db-memory", flag, "0"]);
            assert!(zero.err().unwrap().contains("at least 1"), "{flag}");
        }
        assert!(run(&["--db-memory", "--public-ip", "nope"]).is_err());
        assert!(run(&["--db-memory", "--api-path", "api"]).is_err());
        assert!(run(&["--db-memory", "--tcp-listen"]).is_err());
        assert!(run(&["--db-memory", "--psi", "worker"]).is_err());
        assert!(run(&["--db-memory", "--bogus"]).is_err());
        for gone in [
            "--api-listen=:0",
            "--ws-listen=:0",
            "--hls-listen=:0",
            "--ws-tls",
        ] {
            let e = run(&["--db-memory", gone]).err().unwrap();
            assert!(e.contains("unknown argument"), "{gone}: {e}");
        }
        let max = run(&["--db-memory", "--ppspp-capture-max", "8"]);
        assert!(max.err().unwrap().contains("needs --ppspp-capture"));
        assert!(
            run(&[
                "--db-memory",
                "--ppspp-capture=/tmp/cap",
                "--ppspp-capture-max=0"
            ])
            .is_err()
        );
        let hls = ["--server=a=:0", "--serve=api,hls=a"];
        for url in ["media.example", "ftp://media.example", "http://"] {
            let args = [&["--db-memory"][..], &hls, &["--hls-public-url", url]].concat();
            assert!(run(&args).err().unwrap().contains("http(s)://"), "{url}");
        }
        let lone = run(&["--db-memory", "--hls-public-url", "HTTP://a"]);
        assert!(lone.err().unwrap().contains("hls served"));
        for (args, why) in [
            (&["--server=a"][..], "--server takes"),
            (&["--server==:0"], "--server takes"),
            (&["--server=a="], "--server takes"),
            (&["--server=a=:0,cert=c"], "cert and key go together"),
            (&["--server=a=:0,key=k"], "cert and key go together"),
            (&["--server=a=:0,cert=c,cert=d,key=k"], "--server takes"),
            (&["--server=a=:0,tls"], "--server takes"),
            (&["--server=a=:0", "--server=a=:1"], "named twice"),
            (&["--server=a=:0"], "serves nothing"),
            (&["--server=a=:0", "--serve=api=b"], "no --server b"),
            (&["--serve=api=api"], "no --server api"),
            (&["--server=a=:0", "--serve=web=a"], "no service web"),
            (&["--server=a=:0", "--serve=api,=a"], "no service"),
            (&["--server=a=:0", "--serve=api"], "--serve takes"),
            (&["--server=a=:0", "--serve==a"], "--serve takes"),
            (
                &[
                    "--server=a=:0",
                    "--server=b=:1",
                    "--serve=api,hls=a",
                    "--serve=hls=b",
                ],
                "hls is served by two servers",
            ),
            (
                &["--server=a=:0", "--serve=hls=a"],
                "nothing would start a node",
            ),
        ] {
            let args = [&["--db-memory"][..], args].concat();
            let e = run(&args).err().unwrap();
            assert!(e.contains(why), "{args:?}: {e}");
        }
        assert!(matches!(
            parse(["--help".to_owned()]).unwrap(),
            Command::Help
        ));
    }
}
