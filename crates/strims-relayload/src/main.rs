// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! strims-relayload: runs a relay load ramp, samples a relay host, or makes
//! a run's certificates.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use strims_relayload::profile::Profile;
use strims_relayload::ramp::{DEFAULT_START, DEFAULT_STEP_MS, RampConfig};
use strims_relayload::run::{
    self, DEFAULT_JOIN_CAP, DEFAULT_WINDOW_BYTES, RelayLaunch, RunConfig, free_port,
};
use strims_relayload::sample::{self, Target};
use strims_relayload::tls::RunCerts;
use tokio::task::LocalSet;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
usage:
  strims-relayload run --profile SPEC|FILE --svc PATH [--out DIR] [options]
  strims-relayload sample (--pid PID | --pid-of NAME) [--iface IF] [--interval-ms MS]
  strims-relayload cert --out DIR --ip ADDR...

run starts a home (--svc) and a relay, pairs the relay and assigns it the
profile's swarms as fleetd does, and ramps viewers in this process until
their delivery degrades, writing a run directory under --out
(default target/relayload). The relay runs here unless --relay-exec names
words that run a shell command line on its host (ssh HOST); the relay
there stops when their input closes. With --relay-exec, its paths and
addresses are its host's: --relay-svc, --relay-db, --relay-tls,
--relay-api-listen, --relay-api, --relay-public and --relay-sampler are
required.

run options:
  --tls DIR                 the run's ca.crt, tls.crt, tls.key; made when missing
                            (default OUT/tls)
  --relay-exec WORDS        run the relay's command line through these words
                            (space-separated)
  --relay-svc PATH          the relay's strims-svc (default --svc)
  --relay-db PATH           the relay's store (default: the run directory's, removed after)
  --relay-tls DIR           where the relay reads tls.crt and tls.key (default --tls)
  --relay-api-listen ADDR   the relay's API server (default 127.0.0.1:<free>)
  --relay-api URL           the relay's API from here (default ws://<listen>/api)
  --relay-public ADDR       the address viewers dial (default 127.0.0.1:<free>)
  --relay-bind ADDR         the relay's public server (default --relay-public)
  --relay-sampler WORDS     a command printing the relay host's samples
                            (default: this binary's sample of the local relay)
  --iface IF                the NIC the local sampler reads
  --start N                 weighted viewers in the first step (default 10)
  --step-s S                a step's length (default 30)
  --max-viewers N           stop the ramp at N viewers
  --deadline-s S            end the ramp before a step that would end more than
                            S seconds after the run's start
  --shards N                viewer threads (default: CPUs less one)
  --window-bytes N          a viewer's stream window (default 8 MiB)
  --join-cap N              viewers joining at once, at most (default 4)
  --seed N                  the ramp's seed and repeat number (default 1)
  --cell NAME               the run's cell (default local)
  --env K=V                 a setting recorded with the run (repeatable)
  --commit SHA              the source's commit (default: git's, if any)
  --dirty true|false        whether its tree had changes (with --commit)
";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = args.split_first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = match cmd.as_str() {
        "run" => run_cmd(rest),
        "sample" => sample_cmd(rest),
        "cert" => cert_cmd(rest),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => Err(Usage(format!("unknown command {other}"))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Usage(e)) => {
            eprintln!("strims-relayload: {e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

struct Usage(String);

impl From<String> for Usage {
    fn from(s: String) -> Usage {
        Usage(s)
    }
}

/// Flags as `--name value` pairs, repeatable ones kept in order.
struct Flags(Vec<(String, String)>);

impl Flags {
    fn parse(args: &[String]) -> Result<Flags, Usage> {
        let mut out = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let name = a
                .strip_prefix("--")
                .ok_or_else(|| Usage(format!("unexpected {a}")))?;
            let value = it
                .next()
                .ok_or_else(|| Usage(format!("--{name} needs a value")))?;
            out.push((name.to_string(), value.clone()));
        }
        Ok(Flags(out))
    }

    fn one(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn parsed<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, Usage> {
        self.one(name)
            .map(|v| {
                v.parse()
                    .map_err(|_| Usage(format!("--{name}: bad value {v}")))
            })
            .transpose()
    }

    fn known(&self, names: &[&str]) -> Result<(), Usage> {
        match self.0.iter().find(|(n, _)| !names.contains(&n.as_str())) {
            Some((n, _)) => Err(Usage(format!("unknown flag --{n}"))),
            None => Ok(()),
        }
    }
}

const RUN_FLAGS: &[&str] = &[
    "profile",
    "svc",
    "out",
    "tls",
    "relay-exec",
    "relay-svc",
    "relay-db",
    "relay-tls",
    "relay-api-listen",
    "relay-api",
    "relay-public",
    "relay-bind",
    "relay-sampler",
    "iface",
    "start",
    "step-s",
    "max-viewers",
    "deadline-s",
    "shards",
    "window-bytes",
    "join-cap",
    "seed",
    "cell",
    "env",
    "commit",
    "dirty",
];

/// The flags a relay run through `--relay-exec` needs: its host's paths
/// and addresses, which have no default there.
const REMOTE_RELAY_FLAGS: &[&str] = &[
    "relay-svc",
    "relay-db",
    "relay-tls",
    "relay-api-listen",
    "relay-api",
    "relay-public",
    "relay-sampler",
];

fn run_cmd(args: &[String]) -> Result<(), Usage> {
    let f = Flags::parse(args)?;
    f.known(RUN_FLAGS)?;
    let profile = Profile::parse_arg(
        f.one("profile")
            .ok_or(Usage("--profile is required".into()))?,
    )
    .map_err(|e| Usage(e.to_string()))?;
    let svc = PathBuf::from(f.one("svc").ok_or(Usage("--svc is required".into()))?);
    let out = PathBuf::from(f.one("out").unwrap_or("target/relayload"));
    let tls = f.one("tls").map_or_else(|| out.join("tls"), PathBuf::from);
    let exec: Vec<String> = f
        .one("relay-exec")
        .map(|w| w.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    if !exec.is_empty()
        && let Some(missing) = REMOTE_RELAY_FLAGS.iter().find(|n| f.one(n).is_none())
    {
        return Err(Usage(format!("--relay-exec needs --{missing}")));
    }
    let api_listen: SocketAddr = match f.parsed("relay-api-listen")? {
        Some(a) => a,
        None => SocketAddr::from(([127, 0, 0, 1], free_port()?)),
    };
    let public: SocketAddr = match f.parsed("relay-public")? {
        Some(a) => a,
        None => SocketAddr::from(([127, 0, 0, 1], free_port()?)),
    };
    std::fs::create_dir_all(&out).map_err(|e| Usage(format!("{}: {e}", out.display())))?;
    let mut env = BTreeMap::new();
    for kv in f.all("env") {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| Usage(format!("--env {kv}: not K=V")))?;
        env.insert(k.to_string(), v.to_string());
    }
    let (commit, dirty) = match f.one("commit") {
        Some(c) => (Some(c.to_string()), f.parsed("dirty")?),
        None if f.one("dirty").is_some() => {
            return Err(Usage("--dirty needs --commit".into()));
        }
        None => git_head(),
    };
    let shards = match f.parsed("shards")? {
        Some(n) => n,
        None => {
            std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1))
        }
    };
    let config = RunConfig {
        profile,
        svc: svc.clone(),
        out: out.clone(),
        tls: tls.clone(),
        relay: RelayLaunch {
            exec,
            svc: f.one("relay-svc").map_or(svc, PathBuf::from),
            db: f.one("relay-db").map(PathBuf::from),
            tls: f.one("relay-tls").map_or(tls, PathBuf::from),
            api_listen,
            api_url: f
                .one("relay-api")
                .map_or_else(|| format!("ws://{api_listen}/api"), String::from),
            public,
            bind: f.parsed("relay-bind")?.unwrap_or(public),
            sampler: f
                .one("relay-sampler")
                .map(|w| w.split_whitespace().map(String::from).collect()),
            iface: f.one("iface").map(String::from),
        },
        ramp: RampConfig {
            start: f.parsed("start")?.unwrap_or(DEFAULT_START),
            step_ms: f
                .parsed::<i64>("step-s")?
                .map_or(DEFAULT_STEP_MS, |s| s * 1000),
            max_viewers: f.parsed("max-viewers")?.unwrap_or(u32::MAX),
            seed: f.parsed("seed")?.unwrap_or(1),
        },
        shards,
        window_bytes: f.parsed("window-bytes")?.unwrap_or(DEFAULT_WINDOW_BYTES),
        join_cap: f.parsed("join-cap")?.unwrap_or(DEFAULT_JOIN_CAP),
        deadline_ms: f.parsed::<i64>("deadline-s")?.map(|s| s * 1000),
        cell: f.one("cell").unwrap_or("local").to_string(),
        env,
        commit,
        dirty,
    };
    let rt = runtime()?;
    match rt.block_on(LocalSet::new().run_until(run::run(config))) {
        Ok(dir) => {
            println!("{}", dir.display());
            Ok(())
        }
        Err(e) => {
            eprintln!("strims-relayload: {e}");
            std::process::exit(1);
        }
    }
}

fn sample_cmd(args: &[String]) -> Result<(), Usage> {
    let f = Flags::parse(args)?;
    f.known(&["pid", "pid-of", "iface", "interval-ms"])?;
    let target = match (f.parsed::<u32>("pid")?, f.one("pid-of")) {
        (Some(pid), None) => Target::Pid(pid),
        (None, Some(name)) => Target::Name(name.into()),
        _ => return Err(Usage("one of --pid and --pid-of".into())),
    };
    let interval = Duration::from_millis(f.parsed("interval-ms")?.unwrap_or(1000));
    let rt = runtime()?;
    let mut out = std::io::stdout();
    rt.block_on(sample::run(
        target,
        f.one("iface").map(String::from),
        interval,
        &mut out,
    ))
    .map_err(|e| Usage(format!("sampling: {e}")))
}

fn cert_cmd(args: &[String]) -> Result<(), Usage> {
    let f = Flags::parse(args)?;
    f.known(&["out", "ip"])?;
    let out = PathBuf::from(f.one("out").ok_or(Usage("--out is required".into()))?);
    let names: Vec<String> = f.all("ip").into_iter().map(String::from).collect();
    if names.is_empty() {
        return Err(Usage("--ip is required".into()));
    }
    let certs = RunCerts::new(&names).map_err(|e| Usage(e.to_string()))?;
    let paths = certs
        .write(&out)
        .map_err(|e| Usage(format!("{}: {e}", out.display())))?;
    println!("{}", paths.ca.display());
    Ok(())
}

fn runtime() -> Result<tokio::runtime::Runtime, Usage> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Usage(format!("the runtime: {e}")))
}

/// This checkout's commit and whether its tree is dirty, where git runs.
fn git_head() -> (Option<String>, Option<bool>) {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let commit = git(&["rev-parse", "HEAD"]);
    let dirty = commit
        .as_ref()
        .and_then(|_| git(&["status", "--porcelain", "--untracked-files=no"]))
        .map(|s| !s.is_empty());
    (commit, dirty)
}
