// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The headless service: runs a profile's node, and serves the UI's
//! frontend RPC, the node's WebSocket links, its HLS streams and the
//! bootstrap API on the HTTP servers its config defines.
//!
//! [`Svc`] opens the profiles' stores in one redb file, runs their
//! sessions through a [`Manager`] with the node session factory
//! ([`NodeFactory`]), and accepts the UI's WebSocket connections at its
//! API path. A connection starts with only the auth service bound;
//! signing in or up starts the profile's node and binds its frontends on
//! the connection. A process runs one profile's node at a time. Each
//! start records the sign-in on the profile's record of this device,
//! named [`Config::device`] when it is set.
//!
//! # Servers
//!
//! Each of [`Config::servers`] listens on its address, over TLS with its
//! certificate if it has one, and serves the [`Service`]s it names
//! ([`server`] routes its connections). A service no server names isn't
//! served, and none is served twice: one server may serve all four, or
//! each its own. The API creates profiles and runs their nodes for
//! whoever reaches it, so a public node serves it only on a private
//! address.
//!
//! # Connections
//!
//! Each WebSocket message carries whole varint-delimited RPC calls, as the
//! UI sends them. The upgrade reads the `session_key` cookie, 32 bytes in
//! padded URL-safe base64, and sets it on the response; a missing or
//! malformed one is replaced by a new random key. The key seals the
//! session tokens of sign-ins that persist, so a browser that keeps the
//! cookie can sign in with its token again.
//!
//! # Bounds
//!
//! No client keeps the others out: each server's connections, and the
//! requests the servers hold open (low-latency HLS requests waiting on
//! their stream, the bootstrap API's event streams), are shared fairly
//! among clients by source, an IPv4 address or an IPv6 /48, at most
//! [`Config::max_connections`] of each in all ([`DEFAULT_MAX_CONNECTIONS`]
//! by default) and [`Config::max_connections_per_source`] from one
//! source. A newcomer past them pushes out the busiest source's
//! ([`fair`] has the rule), so a client holding many connections holds
//! them against its own newcomers and others' at the busiest's cost. The
//! API's connections, which each buffer a message of up to 10 MiB, share
//! at most 64 places besides, by the same rule.
//!
//! # HLS
//!
//! With a server serving [`Service::Hls`], the service answers players'
//! HTTP requests for the running profile's HLS streams there, from the
//! factory's [`HlsRoutes`](strims_video::hls::HlsRoutes), within the HTTP
//! bounds of [`HlsSettings`](strims_video::HlsSettings). The node's video
//! control then supports HLS egress
//! ([`HlsSettings::serve`](strims_video::HlsSettings::serve)), and its
//! playlist URLs start with
//! [`HlsSettings::base_url`](strims_video::HlsSettings::base_url) when
//! the device's HLS config names no public server address. Without the
//! server, HLS egress is unsupported.
//!
//! The playlists are low-latency HLS with parts of
//! [`HlsSettings::part_target`](strims_video::HlsSettings::part_target)
//! (1 s by default, `--hls-part-target`), whose players start
//! [`HlsSettings::part_hold_back`](strims_video::HlsSettings::part_hold_back)
//! behind live (6 s by default, `--hls-part-hold-back`; a hold-back under
//! three part targets is raised to them, with a warning when the service
//! starts): a player that loads parts holds
//! a blocking reload and the hinted part open, each answered as its part
//! comes, over HTTP/2 on one connection. Safari plays parts at low
//! latency only over HTTP/2, so only over TLS.
//!
//! An empty base URL becomes one at the server's port. Without TLS, it
//! is `http://` and the server's IP, or for an unspecified address
//! [`AppConfig::public_ip`], else [`AppConfig::ws_public_hostname`]. Over
//! TLS, it is `https://` and the first of those three the certificate
//! names, else the first host the certificate names (a DNS name that isn't
//! a wildcard, else an IP address), else the first of the three, with a
//! warning. With none of them, the base URL stays empty and the HLS config
//! must name the address. The base URL is set when the service starts.
//!
//! # TLS
//!
//! A server with a [`TlsConfig`] serves HTTPS and `wss://` with the
//! operator's certificate: a PEM file of its chain, the service's own
//! certificate first, and one of its private key. The service doesn't
//! start unless both load and match. HTTP/2 goes to the clients whose
//! handshake offers it, on a server serving HLS or the bootstrap API, and
//! HTTP/1.1 to the others. A connection's handshake counts toward the
//! time it has for its request head
//! ([`HlsSettings::request_head_timeout`](strims_video::HlsSettings::request_head_timeout)).
//! Every [`TlsConfig::reload_interval`] the files are checked, and a
//! renewed pair serves the connections accepted after it loads.
//!
//! The node's `wss://` link URIs, from a server serving [`Service::Links`]
//! over TLS, name [`AppConfig::ws_public_hostname`] when it is set.
//! Otherwise they name the first of [`AppConfig::public_ip`] and the
//! server's address that the certificate names, else the first host the
//! certificate names, else the first of the two, with a warning: so a
//! browser, which dials only `wss://`, reaches a node on a LAN at a URI
//! its certificate verifies. Native nodes verify it with
//! [`AppConfig::tls_roots`] besides the public roots, or not at all for a
//! bootstrap client that skips verification.
//!
//! An HTTP/2 player makes one TLS handshake for all its requests. One that
//! speaks only HTTP/1.1 makes one for each, since an HTTP/1.1 connection
//! carries one answer: two each target duration, a playlist's and a
//! segment's, a known cost to a phone's battery.
//!
//! A certificate players accept chains to a root their device trusts and
//! names the playlist URL's host: one that is self-signed plays nowhere,
//! and AirPlay and Cast receivers, which fetch the URL themselves, trust
//! only public roots. So the certificate is a DNS name's:
//!
//! - from an ACME CA such as Let's Encrypt through the DNS-01 challenge,
//!   which reaches no port of the host, so it certifies a name for a LAN
//!   address: a public DNS record maps the name to the address, and an
//!   ACME client (certbot, lego, acme.sh) proves the name through the DNS
//!   provider's API and renews the files, which the service reloads. A
//!   resolver that drops private addresses from public answers, as
//!   routers' rebinding protection does, needs the name allowed. Public
//!   CAs certify IP addresses only when they are public;
//! - from `tailscale cert`, for players on the tailnet;
//! - from a private CA whose root each device installs and trusts, for a
//!   lab: no receiver takes one.
//!
//! A TLS proxy in front of plain HTTP, its URL the HLS base URL, serves as
//! well.
//!
//! # Command line
//!
//! [`cli`] calls the frontend API the way the UI does, over a running
//! service's API or one it runs on a store for the call, and manages a
//! store's profiles: `strims-svc call`, `methods`, `describe`, `decode`,
//! `encode` and `profiles` ([`cli::USAGE`]).
//!
//! # Headless profile
//!
//! With [`Config::profile`], the service signs the profile in and starts
//! its node as it starts, without a UI: a UI that signs in to the profile
//! later joins the same session. The profile must exist in the store; a
//! failed sign-in fails the start.
//!
//! # Bootstrap API
//!
//! With [`Config::bootstrap`] and a server serving [`Service::Bootstrap`],
//! that server answers the bootstrap API under `/api/v1/` for the profile
//! whose node runs, the headless one or the first a UI signs in, so a
//! browser opens a stream of a network it isn't a member of yet in one
//! step:
//!
//! - `GET /api/v1/directory/events`: a stream of the networks' media
//!   listings, uvarint-delimited `FrontendWatchListingsResponse`s as the
//!   directory frontend's `WatchListings` has them, each snippet's inline
//!   images as the paths of the thumbnail route, and an empty message
//!   after 15 s without another;
//! - `GET /api/v1/directory/thumbnails/<network>/<listing id>/<digest>`:
//!   the image of the listing's snippet with that SHA-256, in hex;
//! - `GET /api/v1/invitation/<network>`: a new `Invitation` to the network,
//!   whose bootstrap client dials [`BootstrapConfig::ws_url`].
//!
//! A network in a path is its key in unpadded URL-safe base64. The API
//! serves the networks the config names, or every network the profile
//! owns when it names none: a network one of the profile's devices holds
//! the CA of. A headless profile must own each network named, or the
//! service doesn't start. Until a profile's node runs, the API's paths
//! answer 503.
//!
//! # Threads
//!
//! [`Svc`] runs inside a tokio `LocalSet`, on one thread. The running
//! profile's PSI sessions compute on a thread of their own by default
//! ([`PsiMode::Thread`] in [`Config::app`]), so the node's I/O goes on
//! while a session computes.

mod api;
mod bootstrap;
pub mod cli;
mod fair;
mod http;
mod http2;
mod server;
mod tls;

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration as StdDuration;

use futures_util::{Sink, Stream};
use rand_core::SeedableRng;
use strims_base::rng::DetRng;
use strims_dao::Table;
use strims_dao::schema::network::{Networks, is_owned, network_key};
use strims_kv_redb::RedbKv;
use strims_node::app::{
    AppConfig, AppRuntime, NodeFactory, NodeTimer, PsiMode, StartError, WsListen,
};
use strims_node::{NodeInfo, SystemClock, TokioNet};
use strims_rpc::Client;
use strims_session::{Manager, Session};
use tokio::net::TcpListener;
use tokio::task::{AbortHandle, spawn_local};

use crate::fair::Fair;
pub use crate::fair::{DEFAULT_MAX_CONNECTIONS, DEFAULT_PER_SOURCE};
use crate::server::{Served, Server};
pub use crate::tls::TlsError;
use crate::tls::{Certificate, Tls};

type Factory = NodeFactory<TokioNet, SystemClock>;
type SvcTimer = NodeTimer<SystemClock>;
type SvcManager = Manager<RedbKv, Factory, SvcTimer>;
type SvcRuntime = AppRuntime<RedbKv, TokioNet, SystemClock>;

/// Where the profiles' stores live.
#[derive(Clone, Debug)]
pub enum Db {
    /// A redb file, created if it doesn't exist.
    File(PathBuf),
    /// Memory, gone when the service stops.
    Memory,
}

/// How the service runs.
#[derive(Clone)]
pub struct Config {
    /// The HTTP servers and what each serves (see
    /// [Servers](crate#servers)).
    pub servers: Vec<ServerConfig>,
    /// The path the API upgrades WebSocket connections at.
    pub api_path: String,
    pub db: Db,
    /// How a signed-in profile's node runs; by default its PSI sessions
    /// compute on their own thread ([`PsiMode::Thread`]). Its
    /// [`ws_listen`](AppConfig::ws_listen) is the server's that serves
    /// [`Service::Links`], so it is unset. The service sets
    /// [`HlsSettings::serve`](strims_video::HlsSettings::serve) in its
    /// video config, and fills an empty
    /// [`HlsSettings::base_url`](strims_video::HlsSettings::base_url).
    pub app: AppConfig,
    /// The most connections a server holds at once, and requests the
    /// servers hold open ([Bounds](crate#bounds)).
    pub max_connections: usize,
    /// The most of either from one source.
    pub max_connections_per_source: usize,
    /// The profile whose node runs from the start
    /// ([headless](crate#headless-profile)); `None` starts a node only
    /// when a UI signs in.
    pub profile: Option<ProfileLogin>,
    /// The name the profile's record of this device carries, written at
    /// each session start; `None` leaves the record's.
    pub device: Option<String>,
    /// The [bootstrap API](crate#bootstrap-api), on the server that serves
    /// [`Service::Bootstrap`]: the two go together.
    pub bootstrap: Option<BootstrapConfig>,
}

/// An HTTP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// `host:port` it listens on; port 0 picks one.
    pub listen: String,
    /// Its certificate; `None` serves without TLS.
    pub tls: Option<TlsConfig>,
    /// What it serves.
    pub services: BTreeSet<Service>,
}

impl ServerConfig {
    /// A server on `listen` of `services`, without TLS.
    pub fn new(listen: impl Into<String>, services: impl IntoIterator<Item = Service>) -> Self {
        ServerConfig {
            listen: listen.into(),
            tls: None,
            services: services.into_iter().collect(),
        }
    }
}

/// What a server serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Service {
    /// The UI's frontend RPC, at [`Config::api_path`].
    Api,
    /// The running node's WebSocket links, at `/<hex profile key>`.
    Links,
    /// The running profile's HLS streams.
    Hls,
    /// The [bootstrap API](crate#bootstrap-api), under `/api/v1/`.
    Bootstrap,
}

impl Service {
    pub const ALL: [Service; 4] = [
        Service::Api,
        Service::Links,
        Service::Hls,
        Service::Bootstrap,
    ];

    /// Its name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Service::Api => "api",
            Service::Links => "links",
            Service::Hls => "hls",
            Service::Bootstrap => "bootstrap",
        }
    }

    /// The service named `name` on the command line.
    pub fn from_name(name: &str) -> Option<Service> {
        Service::ALL.into_iter().find(|s| s.name() == name)
    }
}

impl std::fmt::Display for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A profile's name and password, which the service signs in with.
#[derive(Clone)]
pub struct ProfileLogin {
    pub name: String,
    pub password: String,
}

impl std::fmt::Debug for ProfileLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileLogin")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What the [bootstrap API](crate#bootstrap-api) serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapConfig {
    /// The keys of the networks it serves, each one the running profile
    /// owns; empty serves every network the running profile owns.
    pub networks: Vec<Vec<u8>>,
    /// The `ws://` or `wss://` URL the node's links are reached at,
    /// without the profile key; a browser dials only `wss://`. Its
    /// invitations' bootstrap client dials it and the running profile's
    /// key in hex.
    pub ws_url: String,
}

/// How often a [`TlsConfig`] checks its files by default.
pub const DEFAULT_TLS_RELOAD_INTERVAL: StdDuration = StdDuration::from_secs(60);

/// The operator's certificate, which a server serves TLS with (see
/// [TLS](crate#tls)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsConfig {
    /// A PEM file of the certificate chain, the service's own certificate
    /// first.
    pub cert_path: PathBuf,
    /// A PEM file of its private key, in PKCS #8, PKCS #1 (RSA) or SEC1
    /// (EC).
    pub key_path: PathBuf,
    /// How often the files are checked for a renewed certificate; zero
    /// never checks.
    pub reload_interval: StdDuration,
}

impl TlsConfig {
    /// The certificate in these files, checked every
    /// [`DEFAULT_TLS_RELOAD_INTERVAL`].
    pub fn new(cert_path: impl Into<PathBuf>, key_path: impl Into<PathBuf>) -> TlsConfig {
        TlsConfig {
            cert_path: cert_path.into(),
            key_path: key_path.into(),
            reload_interval: DEFAULT_TLS_RELOAD_INTERVAL,
        }
    }
}

/// The address the API listens on by default.
pub const DEFAULT_API_LISTEN: &str = "127.0.0.1:8083";

impl Default for Config {
    fn default() -> Self {
        Config {
            servers: vec![ServerConfig::new(DEFAULT_API_LISTEN, [Service::Api])],
            api_path: "/api".to_owned(),
            db: Db::Memory,
            app: AppConfig {
                psi: PsiMode::Thread,
                ..AppConfig::default()
            },
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_connections_per_source: DEFAULT_PER_SOURCE,
            profile: None,
            device: None,
            bootstrap: None,
        }
    }
}

/// Why the service didn't start.
#[derive(Debug, thiserror::Error)]
pub enum SvcError {
    #[error("{0} is served by more than one server")]
    ServedTwice(Service),
    #[error("the server on {0} serves nothing")]
    ServesNothing(String),
    #[error("the connection bounds must be at least 1")]
    ConnectionBound,
    #[error("the bootstrap API's config and a server serving it go together")]
    BootstrapConfig,
    #[error("the node's WebSocket links are a server's (Service::Links), not app.ws_listen")]
    WsListen,
    #[error("opening the store: {0}")]
    Store(#[from] strims_kv::Error),
    #[error("listening on {listen}: {source}")]
    Listen {
        listen: String,
        source: std::io::Error,
    },
    #[error("drawing a seed from OS entropy: {0}")]
    Entropy(#[from] getrandom::Error),
    #[error("checking the codec stage's ffmpeg: {0}")]
    Ffmpeg(strims_node::codec::ProbeError),
    #[error("loading the TLS certificate: {0}")]
    Tls(#[from] TlsError),
    #[error("signing in the profile {0}: {1}")]
    SignIn(String, strims_dao::Error),
    #[error("starting the profile's node: {0}")]
    Profile(StartError),
    #[error("reading the profile's networks: {0}")]
    Networks(strims_dao::Error),
    #[error("the bootstrap API's network {0} isn't one the profile owns")]
    NotOwner(String),
}

/// A running service. Dropping it stops its servers.
pub struct Svc {
    manager: Rc<SvcManager>,
    servers: Vec<Running>,
    /// The start of HLS playlist URLs; empty for none.
    hls_base_url: String,
    /// Check the certificates' files for renewals.
    watch: Vec<AbortHandle>,
    /// The headless profile's session and node.
    headless: Option<(Rc<Session<RedbKv>>, Rc<SvcRuntime>)>,
}

/// A server, serving.
struct Running {
    addr: SocketAddr,
    /// Its connections.
    connections: Rc<Fair>,
    services: BTreeSet<Service>,
    accept: AbortHandle,
}

/// A certificate the servers serve, loaded once for all that name it.
struct Loaded {
    config: TlsConfig,
    tls: Rc<Tls>,
    cert: Certificate,
    /// The hosts the service advertises over it.
    hosts: Vec<String>,
}

impl Svc {
    /// Opens the store and starts the servers. A config naming an ffmpeg
    /// for the codec stage starts only if
    /// [`probe_ffmpeg`](strims_node::codec::probe_ffmpeg) takes it, and
    /// one with certificates only if they load. Runs inside a tokio
    /// `LocalSet`. A start that fails has released the store when it
    /// returns, so another may open it.
    pub async fn start(config: Config) -> Result<Svc, SvcError> {
        let started = Svc::try_start(config).await;
        if started.is_err() {
            // A headless node that started has its tasks aborted; they
            // drop their hold on the store when next run.
            tokio::task::yield_now().await;
        }
        started
    }

    async fn try_start(config: Config) -> Result<Svc, SvcError> {
        check(&config)?;
        let serving = |service| {
            config
                .servers
                .iter()
                .position(|s| s.services.contains(&service))
        };
        // Each server's certificate, as an index into `loaded`.
        let mut loaded: Vec<Loaded> = Vec::new();
        let mut certs = Vec::with_capacity(config.servers.len());
        for server in &config.servers {
            let Some(c) = &server.tls else {
                certs.push(None);
                continue;
            };
            let same =
                |l: &Loaded| l.config.cert_path == c.cert_path && l.config.key_path == c.key_path;
            let i = match loaded.iter().position(same) {
                Some(i) => i,
                None => {
                    let (tls, cert) = Tls::load(c)?;
                    loaded.push(Loaded {
                        config: c.clone(),
                        tls: Rc::new(tls),
                        cert,
                        hosts: Vec::new(),
                    });
                    loaded.len() - 1
                }
            };
            certs.push(Some(i));
        }
        let mut listeners = Vec::with_capacity(config.servers.len());
        for server in &config.servers {
            let listen = |source| SvcError::Listen {
                listen: server.listen.clone(),
                source,
            };
            let listener = TcpListener::bind(&server.listen).await.map_err(listen)?;
            let addr = listener.local_addr().map_err(listen)?;
            listeners.push((listener, addr));
        }

        // The HLS address goes into the video config the factory takes.
        let mut app = config.app;
        let hls_at = serving(Service::Hls);
        app.video.hls.serve = hls_at.is_some();
        if let Some(i) = hls_at {
            if let Some(floor) = app.video.hls.part_hold_back_floor()
                && app.video.hls.part_hold_back < floor
            {
                tracing::warn!(
                    part_hold_back_ms = app.video.hls.part_hold_back.as_millis(),
                    floor_ms = floor.as_millis(),
                    "the HLS part hold-back is under three part targets: players start three part targets behind"
                );
            }
            let cert = certs.get(i).copied().flatten();
            let addr = listeners.get(i).map(|(_, a)| *a);
            if let Some(addr) = addr {
                if app.video.hls.base_url.is_empty() {
                    let loaded_cert = cert.and_then(|c| loaded.get(c)).map(|l| &l.cert);
                    if let Some(base) = hls_base_url(addr, &app, loaded_cert) {
                        if let Some(l) = cert.and_then(|c| loaded.get_mut(c)) {
                            if !l.cert.valid_for(&base.host) {
                                tracing::warn!(
                                    host = base.host,
                                    "the TLS certificate doesn't name the HLS URLs' host"
                                );
                            }
                            l.hosts.push(base.host);
                        }
                        app.video.hls.base_url = base.url;
                    }
                } else if cert.is_some() && has_scheme(&app.video.hls.base_url, "http://") {
                    tracing::warn!(
                        base_url = app.video.hls.base_url,
                        "HLS is served over TLS, but its base URL is http://"
                    );
                }
            }
        }
        if let Some(i) = serving(Service::Links)
            && let Some((_, addr)) = listeners.get(i)
        {
            let cert = certs.get(i).copied().flatten();
            if let Some(l) = cert.and_then(|c| loaded.get_mut(c))
                && let Some(host) = link_host(&addr.to_string(), &app, &l.cert)
            {
                if !l.cert.valid_for(&host) {
                    tracing::warn!(host, "the TLS certificate doesn't name the link URIs' host");
                }
                l.hosts.push(host.clone());
                app.ws_public_hostname = host;
            }
            app.ws_listen = Some(WsListen::Served {
                addr: *addr,
                secure: cert.is_some(),
            });
        }
        if let Some(ffmpeg) = &app.ffmpeg {
            let version = strims_node::codec::probe_ffmpeg(ffmpeg)
                .await
                .map_err(SvcError::Ffmpeg)?;
            tracing::info!(program = %ffmpeg.program.display(), version, "transcoding with ffmpeg");
        }
        let limits = http::Limits::new(&app.video.hls);
        let hls_base_url = if hls_at.is_some() {
            app.video.hls.base_url.clone()
        } else {
            String::new()
        };
        let per_source = config.max_connections_per_source;
        let held = Fair::new(config.max_connections, per_source);

        let kv = match &config.db {
            Db::File(path) => RedbKv::open(path)?,
            Db::Memory => RedbKv::in_memory()?,
        };
        // Profile keys and sealing nonces come from this rng.
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)?;
        let mut manager = Manager::new(
            kv,
            NodeFactory::new(TokioNet, SystemClock, app),
            NodeTimer(SystemClock),
            std::env::consts::OS,
            DetRng::from_seed(seed),
        );
        if let Some(name) = &config.device {
            manager = manager.with_device(name);
        }
        let manager = Rc::new(manager);
        let headless = match &config.profile {
            Some(login) => Some(headless(&manager, login).await?),
            None => None,
        };
        if let (Some(b), Some((session, _))) = (&config.bootstrap, &headless) {
            check_owned(session, &b.networks).await?;
        }

        let api = serving(Service::Api).map(|_| {
            Rc::new(api::Api::new(
                manager.clone(),
                config.api_path.clone(),
                per_source,
            ))
        });
        let http = (hls_at.is_some() || serving(Service::Bootstrap).is_some()).then(|| {
            let mut http = http::Http::new(
                manager.factory().hls_routes().clone(),
                manager.timer().clone(),
                limits,
                held.clone(),
            );
            if let Some(b) = &config.bootstrap {
                http = http.with_bootstrap(Rc::new(bootstrap::Bootstrap::new(
                    &manager,
                    b,
                    held.clone(),
                )));
            }
            Rc::new(http)
        });
        let links = manager.factory().link_ingress().clone();
        let mut servers = Vec::with_capacity(config.servers.len());
        for ((server, (listener, addr)), cert) in
            config.servers.into_iter().zip(listeners).zip(certs)
        {
            let has = |s| server.services.contains(&s);
            let served = Served {
                api: api.clone().filter(|_| has(Service::Api)),
                links: has(Service::Links).then(|| links.clone()),
                http: http
                    .clone()
                    .filter(|_| has(Service::Hls) || has(Service::Bootstrap)),
                routes: server::routes(&server.services),
            };
            let tls = cert.and_then(|c| loaded.get(c)).map(|l| l.tls.clone());
            let connections = Fair::new(config.max_connections, per_source);
            let s = Rc::new(Server::new(served, tls, &limits, connections.clone()));
            let accept = spawn_local(server::accept(listener, s)).abort_handle();
            servers.push(Running {
                addr,
                connections,
                services: server.services,
                accept,
            });
        }
        let watch = loaded
            .into_iter()
            .filter(|l| !l.tls.reload_interval().is_zero())
            .map(|l| spawn_local(tls::watch(l.tls, l.hosts)).abort_handle())
            .collect();
        Ok(Svc {
            manager,
            servers,
            hls_base_url,
            watch,
            headless,
        })
    }

    /// The address of the server that serves `service`, if one does.
    pub fn addr(&self, service: Service) -> Option<SocketAddr> {
        self.servers
            .iter()
            .find(|r| r.services.contains(&service))
            .map(|r| r.addr)
    }

    /// A UI's connection to the frontend API within the process, which
    /// needs no server serving [`Service::Api`]. As on a WebSocket
    /// connection, only the auth service is bound until a sign-in, and
    /// `session_key` seals the session tokens of sign-ins that persist: a
    /// UI that keeps the key can sign in with its token again. Runs inside
    /// the service's `LocalSet`.
    pub fn connect(&self, session_key: [u8; 32]) -> Client {
        api::connect_local(self.manager.clone(), session_key)
    }

    /// The start of HLS playlist URLs when the HLS config names no public
    /// server address; empty for none, and when HLS isn't served.
    pub fn hls_base_url(&self) -> &str {
        &self.hls_base_url
    }

    /// The running profile's node, once a sign-in started one.
    pub fn node_info(&self) -> Option<NodeInfo> {
        self.manager.factory().running()
    }

    /// The headless profile's public key, if one runs.
    pub fn profile_key(&self) -> Option<&[u8]> {
        let (session, _) = self.headless.as_ref()?;
        session.profile.key.as_ref().map(|k| k.public.as_slice())
    }

    /// A UI's frontend RPC connection over a transport of the caller's: a
    /// stream of received bytes, split anywhere, and a sink of whole Calls.
    /// It has no session key, so a persisted sign-in gives the UI the
    /// profile key itself to keep. It holds the service's store while it
    /// lives.
    pub fn connect_over<R, W, B, E>(&self, reader: R, writer: W) -> strims_rpc::Connection<R, W>
    where
        R: Stream<Item = Result<B, E>> + Unpin,
        B: AsRef<[u8]>,
        W: Sink<Vec<u8>, Error = E> + Unpin,
    {
        api::frontend(self.manager.clone(), None, reader, writer)
    }

    /// Changes [`AppConfig::max_upload`], for the running node and those
    /// started later.
    pub fn set_max_upload(&self, bytes_per_second: Option<u64>) {
        self.manager.factory().set_max_upload(bytes_per_second);
    }

    /// Stops the servers and the running node.
    pub async fn stop(self) {
        drop(self);
        tokio::task::yield_now().await;
    }
}

impl Drop for Svc {
    fn drop(&mut self) {
        for r in &self.servers {
            r.accept.abort();
            r.connections.close();
        }
        for watch in &self.watch {
            watch.abort();
        }
    }
}

/// Checks that `config`'s servers serve each service once at most, each
/// something, and the bootstrap API with its config.
fn check(config: &Config) -> Result<(), SvcError> {
    for server in &config.servers {
        if server.services.is_empty() {
            return Err(SvcError::ServesNothing(server.listen.clone()));
        }
    }
    for service in Service::ALL {
        let servers = config.servers.iter();
        if servers.filter(|s| s.services.contains(&service)).count() > 1 {
            return Err(SvcError::ServedTwice(service));
        }
    }
    let bootstrap_served = config
        .servers
        .iter()
        .any(|s| s.services.contains(&Service::Bootstrap));
    if bootstrap_served != config.bootstrap.is_some() {
        return Err(SvcError::BootstrapConfig);
    }
    if config.app.ws_listen.is_some() {
        return Err(SvcError::WsListen);
    }
    if config.max_connections == 0 || config.max_connections_per_source == 0 {
        return Err(SvcError::ConnectionBound);
    }
    Ok(())
}

/// Signs in `login`'s profile and starts its session.
async fn headless(
    manager: &SvcManager,
    login: &ProfileLogin,
) -> Result<(Rc<Session<RedbKv>>, Rc<SvcRuntime>), SvcError> {
    let pk = strims_dao::auth::sign_in(manager.kv(), &login.name, &login.password)
        .await
        .map_err(|e| SvcError::SignIn(login.name.clone(), e))?;
    let running = manager
        .get_or_create(&pk)
        .await
        .map_err(SvcError::Profile)?;
    tracing::info!(name = login.name, "running the profile headless");
    Ok(running)
}

/// Checks that `session`'s profile owns each network in `keys`.
async fn check_owned(session: &Session<RedbKv>, keys: &[Vec<u8>]) -> Result<(), SvcError> {
    let mut tx = session.store.read().await.map_err(SvcError::Networks)?;
    let networks = Networks::get_all(&mut tx)
        .await
        .map_err(SvcError::Networks)?;
    for key in keys {
        let owned = networks
            .iter()
            .any(|n| is_owned(n) && network_key(n) == *key);
        if !owned {
            return Err(SvcError::NotOwner(
                data_encoding::BASE64URL_NOPAD.encode(key),
            ));
        }
    }
    Ok(())
}

/// A base URL of HLS playlists, and its host.
#[derive(Debug, PartialEq, Eq)]
struct BaseUrl {
    url: String,
    /// An IP address without brackets, or a DNS name.
    host: String,
}

/// A host a player may reach the HLS server at.
#[derive(Clone)]
enum Host {
    Ip(IpAddr),
    Name(String),
}

impl Host {
    /// `host` as an IP address if it is one, else as a name.
    fn parse(host: &str) -> Host {
        host.parse()
            .map_or_else(|_| Host::Name(host.to_owned()), Host::Ip)
    }

    fn base_url(self, scheme: &str, port: u16) -> BaseUrl {
        match self {
            Host::Ip(ip) => BaseUrl {
                url: format!("{scheme}://{}", SocketAddr::new(ip, port)),
                host: ip.to_string(),
            },
            Host::Name(name) => BaseUrl {
                url: format!("{scheme}://{name}:{port}"),
                host: name,
            },
        }
    }

    fn valid_for(&self, cert: &Certificate) -> bool {
        match self {
            Host::Ip(ip) => cert.valid_for(&ip.to_string()),
            Host::Name(name) => cert.valid_for(name),
        }
    }
}

/// The base of playlist URLs for HLS served at `addr`, over TLS with
/// `cert` if given, by the rule of [HLS](crate#hls); `None` for no host.
fn hls_base_url(addr: SocketAddr, app: &AppConfig, cert: Option<&Certificate>) -> Option<BaseUrl> {
    let mut hosts = Vec::with_capacity(3);
    if !addr.ip().is_unspecified() {
        hosts.push(Host::Ip(addr.ip()));
    }
    hosts.extend(app.public_ip.map(Host::Ip));
    if !app.ws_public_hostname.is_empty() {
        hosts.push(Host::Name(app.ws_public_hostname.clone()));
    }
    let Some(cert) = cert else {
        return hosts
            .into_iter()
            .next()
            .map(|h| h.base_url("http", addr.port()));
    };
    let named = hosts.iter().find(|h| h.valid_for(cert)).cloned();
    named
        .or_else(|| cert.names().first().map(|n| Host::parse(n)))
        .or_else(|| hosts.into_iter().next())
        .map(|h| h.base_url("https", addr.port()))
}

/// The host the node's `wss://` link URIs name for a WebSocket listener at
/// `listen` (`host:port`), by the rule of [TLS](crate#tls): an IP address
/// without brackets, or a DNS name; `None` for no host.
fn link_host(listen: &str, app: &AppConfig, cert: &Certificate) -> Option<String> {
    if !app.ws_public_hostname.is_empty() {
        return Some(app.ws_public_hostname.clone());
    }
    let mut hosts: Vec<String> = app.public_ip.iter().map(ToString::to_string).collect();
    if let Some((host, _)) = listen.rsplit_once(':') {
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let unspecified = host.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified());
        if !host.is_empty() && !unspecified {
            hosts.push(host.to_owned());
        }
    }
    let named = hosts.iter().find(|h| cert.valid_for(h)).cloned();
    named
        .or_else(|| cert.names().into_iter().next())
        .or_else(|| hosts.into_iter().next())
}

/// Whether `url` starts with `scheme`, in any case.
fn has_scheme(url: &str, scheme: &str) -> bool {
    url.get(..scheme.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::tls::testing::{dir, self_signed, write};

    fn at(a: &str) -> SocketAddr {
        a.parse().unwrap()
    }

    fn url(addr: &str, app: &AppConfig, cert: Option<&Certificate>) -> String {
        hls_base_url(at(addr), app, cert).map_or(String::new(), |b| b.url)
    }

    #[test]
    fn hls_base_urls_name_a_reachable_address() {
        let mut app = AppConfig::default();
        assert_eq!(url("127.0.0.1:8082", &app, None), "http://127.0.0.1:8082");
        assert_eq!(url("[::1]:8082", &app, None), "http://[::1]:8082");
        assert_eq!(url("0.0.0.0:8082", &app, None), "");
        app.ws_public_hostname = "node.example".into();
        assert_eq!(url("0.0.0.0:8082", &app, None), "http://node.example:8082");
        app.public_ip = Some("2001:db8::1".parse().unwrap());
        assert_eq!(url("[::]:8082", &app, None), "http://[2001:db8::1]:8082");
        let base = hls_base_url(at("[::]:8082"), &app, None).unwrap();
        assert_eq!(base.host, "2001:db8::1");
    }

    #[test]
    fn hls_base_urls_over_tls_name_a_host_the_certificate_names() {
        let dir = dir("base-url");
        let load = |names: &[&str]| {
            let (cert, key, _) = self_signed(names);
            let (c, k) = write(&dir, &cert, &key);
            Certificate::load(&c, &k).unwrap()
        };
        let mut app = AppConfig::default();

        // The listener's IP, then the public IP, then the public hostname.
        let ips = load(&["10.0.0.1", "2001:db8::1"]);
        assert_eq!(
            url("10.0.0.1:8443", &app, Some(&ips)),
            "https://10.0.0.1:8443"
        );
        app.public_ip = Some("2001:db8::1".parse().unwrap());
        app.ws_public_hostname = "node.example".into();
        assert_eq!(
            url("10.0.0.2:8443", &app, Some(&ips)),
            "https://[2001:db8::1]:8443"
        );
        let names = load(&["*.example", "media.example", "node.example"]);
        assert_eq!(
            url("10.0.0.1:8443", &app, Some(&names)),
            "https://node.example:8443"
        );

        // Else the certificate's first DNS name that isn't a wildcard.
        app.ws_public_hostname = String::new();
        let base = hls_base_url(at("0.0.0.0:8443"), &app, Some(&names)).unwrap();
        assert_eq!(base.url, "https://media.example:8443");
        assert_eq!(base.host, "media.example");
        app.public_ip = None;
        assert_eq!(
            url("0.0.0.0:8443", &app, Some(&names)),
            "https://media.example:8443"
        );

        // Else the first host, which the certificate doesn't name.
        let wildcard = load(&["*.example"]);
        let base = hls_base_url(at("10.0.0.1:8443"), &app, Some(&wildcard)).unwrap();
        assert_eq!(base.url, "https://10.0.0.1:8443");
        assert!(!wildcard.valid_for(&base.host));
        assert_eq!(
            hls_base_url(at("0.0.0.0:8443"), &app, Some(&wildcard)),
            None
        );

        // A certificate of IP addresses alone names its first.
        assert_eq!(
            url("0.0.0.0:8443", &app, Some(&ips)),
            "https://10.0.0.1:8443"
        );
        let v6 = load(&["2001:db8::1"]);
        assert_eq!(
            url("[::]:8443", &app, Some(&v6)),
            "https://[2001:db8::1]:8443"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn certificates_name_their_dns_names_then_their_ips() {
        let dir = dir("names");
        let (cert, key, _) = self_signed(&["10.0.0.9", "node.example", "*.example", "::1"]);
        let (c, k) = write(&dir, &cert, &key);
        let cert = Certificate::load(&c, &k).unwrap();
        assert_eq!(cert.names(), ["node.example", "10.0.0.9", "::1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_uris_name_a_host_the_certificate_names() {
        let dir = dir("link-host");
        let load = |names: &[&str]| {
            let (cert, key, _) = self_signed(names);
            let (c, k) = write(&dir, &cert, &key);
            Certificate::load(&c, &k).unwrap()
        };
        let lab = load(&["10.0.0.9"]);
        let mut app = AppConfig::default();

        // On an unspecified address, the certificate's host.
        assert_eq!(link_host("0.0.0.0:8082", &app, &lab).unwrap(), "10.0.0.9");
        assert_eq!(link_host("[::]:8082", &app, &lab).unwrap(), "10.0.0.9");
        // The listener's address or the public IP the certificate names.
        let two = load(&["10.0.0.2", "10.0.0.1"]);
        assert_eq!(link_host("10.0.0.1:8082", &app, &two).unwrap(), "10.0.0.1");
        app.public_ip = Some("10.0.0.2".parse().unwrap());
        assert_eq!(link_host("10.0.0.1:8082", &app, &two).unwrap(), "10.0.0.2");
        // Else the certificate's host, over a public IP it doesn't name.
        assert_eq!(link_host("0.0.0.0:8082", &app, &lab).unwrap(), "10.0.0.9");
        // Else the first of them, which the certificate doesn't name.
        let wildcard = load(&["*.example"]);
        assert_eq!(
            link_host("0.0.0.0:8082", &app, &wildcard).unwrap(),
            "10.0.0.2"
        );
        app.public_ip = None;
        assert_eq!(link_host("0.0.0.0:8082", &app, &wildcard), None);
        // An operator's public hostname stands.
        app.ws_public_hostname = "node.example".into();
        assert_eq!(
            link_host("0.0.0.0:8082", &app, &lab).unwrap(),
            "node.example"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
