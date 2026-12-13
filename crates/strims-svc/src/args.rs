// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The command line.

use std::net::IpAddr;
use std::path::PathBuf;

use data_encoding::BASE64URL_NOPAD;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use strims_base::time::Duration;
use strims_node::CaptureConfig;
use strims_node::app::PsiMode;
use strims_node::codec::FfmpegConfig;
use strims_svc::{BootstrapConfig, Config, Db, ProfileLogin, TlsConfig, cli};
use strims_video::codec::ffmpeg::FfmpegSettings;
use strims_video::codec::{MAX_RENDITIONS, RenditionPlan};

pub(crate) const USAGE: &str = "\
usage: strims-svc (--db <path> | --db-memory) [options]
       strims-svc (call | methods | describe | decode | encode | profiles) ...
                                  (`strims-svc call --help` describes them)

Runs a profile's node, serves the UI's frontend RPC over WebSocket, and
serves the node's HLS streams to players over HTTP, or HTTPS with a
certificate. Its commands call that frontend API from the command line,
as the UI does, and manage a store's profiles.

options:
  --db <path>               the redb file holding the profiles' stores
  --db-memory               keep the stores in memory
  --api-listen <host:port>  where the UI connects (default 127.0.0.1:8083)
  --api-path <path>         the API's WebSocket path (default /api)
  --tcp-listen <host:port>  where the node accepts TCP links
  --ws-listen <host:port>   where the node accepts WebSocket links
  --public-ip <ip>          the address link URIs advertise for listeners
                            on an unspecified address
  --public-hostname <host>  the host WebSocket link URIs advertise
  --ws-public-port <port>   the port WebSocket link URIs advertise
  --allow-insecure-ws       dial ws:// links, which TLS doesn't protect
  --ws-tls                  the --ws-listen listener takes wss:// links with
                            the --tls-cert certificate, and its link URIs are
                            wss:// at --public-hostname, else the first of
                            --public-ip and its address the certificate
                            names, else the certificate's first name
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
  --max-connections <n>     UI connections served at once (default 64)
  --hls-listen <host:port>  where players fetch HLS over HTTP; without it,
                            HLS egress is unsupported
  --hls-public-url <url>    the http(s):// URL playlist URLs start with when
                            the HLS config sets no public address (default
                            http:// and the HLS address; for an unspecified
                            address, the public IP or hostname at its port;
                            with --tls-cert, https:// and the first of those
                            the certificate names, else its DNS name)
  --hls-part-target <secs>  the most a low-latency HLS part lasts, from 0.1
                            to the 4 s segment target; 0 serves whole
                            segments alone (default 1)
  --hls-part-hold-back <secs>
                            how far behind live players of parts start, up
                            to 60; three part targets at least, a shorter
                            one raised to them (default 6)
  --tls-cert <path>         serve HLS over HTTPS (HTTP/2 or HTTP/1.1), the
                            API with --api-tls and the node's links with
                            --ws-tls, with the certificate chain in this PEM
                            file, the service's own first
  --tls-key <path>          the PEM file of the certificate's private key
  --api-tls                 the API takes wss:// connections, with the
                            --tls-cert certificate
  --ffmpeg <path>           the ffmpeg (7.1 or later, with libx264) the node
                            transcodes with: it turns HEVC and AV1 publishes
                            into the H.264 stream every viewer can play
  --renditions <list>       with --ffmpeg, the renditions made of every
                            stream below its shorter side, each another
                            swarm the node seeds: comma-separated
                            <side>p<fps>@<bitrate>, such as
                            720p60@3000k,480p30@1200k (default none)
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
  --bootstrap-ws-url <url>  serve the bootstrap API under /api/v1/ on the
                            --hls-listen listener for the profile whose node
                            runs (--profile, or the first API sign-in); 503
                            until one runs. The ws:// or wss:// URL the
                            --ws-listen listener is reached at, which its
                            invitations dial with the profile's key
                            appended; browsers dial only wss://: --ws-tls,
                            or a TLS proxy
  --bootstrap-network <key> serve the bootstrap API for this network alone,
                            its key in unpadded URL-safe base64, one the
                            profile owns (a device of it holds the
                            network's CA); repeatable. Without it, the API
                            serves every network the profile owns
  --help                    print this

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
    let mut tls_cert = None;
    let mut tls_key = None;
    let mut api_tls = false;
    let mut ws_tls = false;
    let mut tls_ca = Vec::new();
    let mut profile = None;
    let mut password_file = None;
    let mut device = None;
    let mut bootstrap_networks = Vec::new();
    let mut bootstrap_ws_url = None;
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
            "--api-listen" => config.api_listen = value()?,
            "--api-path" => {
                let path = value()?;
                if !path.starts_with('/') {
                    return Err(format!("--api-path must start with /: {path}"));
                }
                config.api_path = path;
            }
            "--tcp-listen" => app.tcp_listen = Some(value()?),
            "--ws-listen" => app.ws_listen = Some(value()?),
            "--public-ip" => app.public_ip = Some(number::<IpAddr>(&flag, &value()?)?),
            "--public-hostname" => app.ws_public_hostname = value()?,
            "--ws-public-port" => app.ws_public_port = number(&flag, &value()?)?,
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
            "--max-connections" => config.max_connections = number(&flag, &value()?)?,
            "--hls-listen" => config.hls_listen = Some(value()?),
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
            "--tls-cert" => tls_cert = Some(PathBuf::from(value()?)),
            "--tls-key" => tls_key = Some(PathBuf::from(value()?)),
            "--api-tls" => api_tls = true,
            "--ws-tls" => ws_tls = true,
            "--tls-ca" => tls_ca.push(PathBuf::from(value()?)),
            "--ffmpeg" => {
                app.ffmpeg = Some(FfmpegConfig {
                    program: PathBuf::from(value()?),
                    settings: FfmpegSettings::default(),
                })
            }
            "--renditions" => app.video.ingress.transcode.ladder = ladder(&value()?)?,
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
    if config.hls_listen.is_none() && !config.app.video.hls.base_url.is_empty() {
        return Err("--hls-public-url needs --hls-listen".to_owned());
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
    config.device = device;
    config.bootstrap = match bootstrap_ws_url {
        None if bootstrap_networks.is_empty() => None,
        None => return Err("--bootstrap-network needs --bootstrap-ws-url".to_owned()),
        Some(_) if config.hls_listen.is_none() => {
            return Err("--bootstrap-ws-url needs --hls-listen".to_owned());
        }
        Some(ws_url) => Some(BootstrapConfig {
            networks: bootstrap_networks,
            ws_url,
        }),
    };
    if ws_tls && config.app.ws_listen.is_none() {
        return Err("--ws-tls needs --ws-listen".to_owned());
    }
    config.tls = match (tls_cert, tls_key) {
        (Some(cert), Some(key)) => {
            if config.hls_listen.is_none() && !api_tls && !ws_tls {
                return Err(
                    "--tls-cert serves --hls-listen, the API with --api-tls, or links with --ws-tls"
                        .to_owned(),
                );
            }
            Some(TlsConfig {
                api: api_tls,
                links: ws_tls,
                ..TlsConfig::new(cert, key)
            })
        }
        (None, None) if api_tls => return Err("--api-tls needs --tls-cert".to_owned()),
        (None, None) if ws_tls => return Err("--ws-tls needs --tls-cert".to_owned()),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key go together".to_owned()),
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
            "--api-listen",
            "0.0.0.0:9000",
            "--api-path=/manage",
            "--tcp-listen",
            "0.0.0.0:9001",
            "--ws-listen=0.0.0.0:9002",
            "--public-ip",
            "10.0.0.1",
            "--public-hostname=node.example",
            "--ws-public-port",
            "443",
            "--allow-insecure-ws",
            "--max-peers=4",
            "--max-upload",
            "1000000",
            "--label",
            "a",
            "--psi=inline",
            "--max-connections",
            "8",
            "--hls-listen",
            "0.0.0.0:8082",
            "--hls-public-url=https://media.example",
            "--hls-part-target=0.5",
            "--hls-part-hold-back",
            "4.5",
            "--ppspp-capture",
            "/tmp/cap",
            "--ppspp-capture-max=16",
            "--ffmpeg=/opt/ffmpeg/bin/ffmpeg",
            "--tls-cert",
            "/etc/strims/fullchain.pem",
            "--tls-key=/etc/strims/privkey.pem",
            "--api-tls",
            "--ws-tls",
        ])
        .unwrap();
        assert_eq!(
            c.tls,
            Some(TlsConfig {
                api: true,
                links: true,
                ..TlsConfig::new("/etc/strims/fullchain.pem", "/etc/strims/privkey.pem")
            })
        );
        assert!(c.app.video.ingress.transcode.ladder.is_empty());
        let ffmpeg = c.app.ffmpeg.as_ref().unwrap();
        assert_eq!(ffmpeg.program.to_str(), Some("/opt/ffmpeg/bin/ffmpeg"));
        assert_eq!(ffmpeg.settings, FfmpegSettings::default());
        assert!(matches!(&c.db, Db::File(p) if p.to_str() == Some("/tmp/a.redb")));
        assert_eq!(c.api_listen, "0.0.0.0:9000");
        assert_eq!(c.api_path, "/manage");
        assert_eq!(c.app.tcp_listen.as_deref(), Some("0.0.0.0:9001"));
        assert_eq!(c.app.ws_listen.as_deref(), Some("0.0.0.0:9002"));
        assert_eq!(c.app.public_ip, Some("10.0.0.1".parse().unwrap()));
        assert_eq!(c.app.ws_public_hostname, "node.example");
        assert_eq!(c.app.ws_public_port, 443);
        assert!(c.app.allow_insecure_ws);
        assert_eq!(c.app.max_peers, Some(4));
        assert_eq!(c.app.max_upload, Some(1_000_000));
        assert_eq!(c.app.label, "a");
        assert_eq!(c.app.psi, PsiMode::Inline);
        assert_eq!(c.max_connections, 8);
        assert_eq!(c.hls_listen.as_deref(), Some("0.0.0.0:8082"));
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
        assert_eq!(c.api_listen, "127.0.0.1:8083");
        assert_eq!(c.api_path, "/api");
        assert_eq!(c.app.tcp_listen, None);
        assert!(!c.app.allow_insecure_ws);
        assert_eq!(c.app.max_peers, None);
        assert_eq!(c.app.max_upload, None);
        assert_eq!(c.app.psi, PsiMode::Thread);
        assert_eq!(c.hls_listen, None);
        assert_eq!(c.app.video.hls.base_url, "");
        assert_eq!(c.app.video.hls.part_target, Duration::from_secs(1));
        assert_eq!(c.app.video.hls.part_hold_back, Duration::from_secs(6));
        assert_eq!(c.app.ppspp_capture, None);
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
        assert_eq!(c.tls, None);
        let c = run(&[
            "--db-memory",
            "--hls-listen=:0",
            "--tls-cert=c",
            "--tls-key=k",
        ])
        .unwrap();
        let tls = c.tls.unwrap();
        assert!(!tls.api);
        assert!(!tls.links);
        assert_eq!(tls.reload_interval, strims_svc::DEFAULT_TLS_RELOAD_INTERVAL);
        assert!(c.app.tls_roots.is_empty());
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
            "--hls-listen=127.0.0.1:8084",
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
        bad(&["--profile=owner"], "go together");
        bad(&[&pw], "go together");
        bad(
            &["--profile=owner", "--profile-password-file=/nonexistent/pw"],
            "/nonexistent/pw",
        );
        bad(
            &["--hls-listen=:0", "--profile=owner", &pw, &with_net],
            "--bootstrap-ws-url",
        );
        bad(&[ws], "--bootstrap-ws-url needs --hls-listen");
        bad(
            &["--profile=owner", &pw, &with_net, ws],
            "--bootstrap-ws-url needs --hls-listen",
        );

        // Without a profile or a network named, it serves the profile
        // signed in later, and every network it owns.
        let c = run(&["--db-memory", "--hls-listen=:0", ws]).unwrap();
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
        for flag in ["--max-peers", "--max-upload"] {
            let zero = run(&["--db-memory", flag, "0"]);
            assert!(zero.err().unwrap().contains("at least 1"), "{flag}");
        }
        assert!(run(&["--db-memory", "--public-ip", "nope"]).is_err());
        assert!(run(&["--db-memory", "--api-path", "api"]).is_err());
        assert!(run(&["--db-memory", "--tcp-listen"]).is_err());
        assert!(run(&["--db-memory", "--psi", "worker"]).is_err());
        assert!(run(&["--db-memory", "--bogus"]).is_err());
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
        for url in ["media.example", "ftp://media.example", "http://"] {
            let args = ["--db-memory", "--hls-listen=:0", "--hls-public-url", url];
            assert!(run(&args).err().unwrap().contains("http(s)://"), "{url}");
        }
        let lone = run(&["--db-memory", "--hls-public-url", "HTTP://a"]);
        assert!(lone.err().unwrap().contains("--hls-listen"));
        for (args, why) in [
            (&["--hls-listen=:0", "--tls-cert=c"][..], "go together"),
            (&["--hls-listen=:0", "--tls-key=k"], "go together"),
            (&["--hls-listen=:0", "--api-tls"], "--api-tls needs"),
            (&["--tls-cert=c", "--tls-key=k"], "serves --hls-listen"),
            (&["--ws-listen=:0", "--ws-tls"], "--ws-tls needs --tls-cert"),
            (
                &["--tls-cert=c", "--tls-key=k", "--ws-tls"],
                "--ws-tls needs --ws-listen",
            ),
        ] {
            let args = [&["--db-memory"][..], args].concat();
            let e = run(&args).err().unwrap();
            assert!(e.contains(why), "{args:?}: {e}");
        }
        let api_only = run(&["--db-memory", "--tls-cert=c", "--tls-key=k", "--api-tls"]);
        assert!(api_only.unwrap().tls.unwrap().api);
        let links_only = run(&[
            "--db-memory",
            "--ws-listen=:0",
            "--tls-cert=c",
            "--tls-key=k",
            "--ws-tls",
        ]);
        let tls = links_only.unwrap().tls.unwrap();
        assert!(tls.links && !tls.api);
        assert!(matches!(
            parse(["--help".to_owned()]).unwrap(),
            Command::Help
        ));
    }
}
