// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The native driver: [`NativeIo`] runs a core node on tokio, over a
//! [`Net`]'s sockets and a [`Clock`].
//!
//! [`spawn`] binds the listeners and the WebRTC sockets, builds the node
//! with `strims_node_core::start` and spawns its task on the current
//! runtime. The node task then has the driver spawn, in order: the TCP and
//! WebSocket accept loops, each UDP socket's reader and writer (on a net
//! that models data channels, the channels' driver instead), and the STUN
//! resolver at start; a link's reader then its writer when the link is
//! attached; the queued dials after each pass. A change of the WebRTC
//! listen addresses spawns a task that binds the new sockets, then spawns
//! their readers and writers.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;

use futures_util::StreamExt;
use strims_base::time::{Duration, Time};
use strims_node_core::{
    DialId, IdleOk, Inputs, Interfaces, LinkChannels, LinkKey, LinkTap, LinkTasks, Node,
    NodeConfig, NodeError, NodeEvents, NodeIo, NodeSetup, RtcFactory, SetupStep, SpawnNode,
    TaskGuard, WebRtcConfig, WriteWait,
};
use strims_vnic::DialTarget;
use strims_vnic::tcp::{TcpError, format_tcp_uri};
use strims_vnic::ws::{WsListenAddress, format_ws_uri};
use strims_webrtc::stun::StunServer;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, mpsc};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::Sleep;
use tokio_tungstenite::WebSocketStream;

use crate::clock::{Clock, SimClock, SystemClock};
use crate::ingress::{LinkIngress, Registration, Served};
use crate::link::{self, Input, Transport};
use crate::link_tls::LinkTls;
use crate::model_rtc;
use crate::net::Net;
use crate::rtc::{NativeRtc, UdpTasks, bind_socket, bind_webrtc};
use crate::transport::{self, IoConfig};
use crate::udp;

/// The link interfaces native nodes have: TCP and `wss://` dials.
const NATIVE_INTERFACES: Interfaces = Interfaces {
    tcp: true,
    wss: true,
};

/// Builds the node, binds its listeners and spawns the node task on the
/// current runtime (a current-thread runtime for determinism; turmoil
/// hosts are one). Its WebSocket links take `tls`; [`Node::spawn`] gives
/// them [`LinkTls::default`].
pub async fn spawn_with_tls<N: Net, C: Clock>(
    config: NodeConfig,
    net: N,
    clock: C,
    tls: LinkTls,
) -> Result<(Node, NodeEvents), NodeError> {
    spawn_native(config, net, clock, tls, None).await
}

/// [`spawn_with_tls`], its WebSocket links taken from `served` in place of
/// a listener of its own.
pub(crate) async fn spawn_native<N: Net, C: Clock>(
    config: NodeConfig,
    net: N,
    clock: C,
    tls: LinkTls,
    served: Option<Served<N>>,
) -> Result<(Node, NodeEvents), NodeError> {
    let (setup, io) = NativeIo::bind(&config, net, clock, tls, served).await?;
    let (node, events, task) = strims_node_core::start(&config, setup, io)?;
    tokio::spawn(task.run());
    Ok((node, events))
}

impl<N: Net> SpawnNode<N> for SystemClock {
    fn spawn_node(
        self,
        config: NodeConfig,
        net: N,
    ) -> impl Future<Output = Result<(Node, NodeEvents), NodeError>> + Send {
        spawn_with_tls(config, net, self, LinkTls::default())
    }
}

impl<N: Net> SpawnNode<N> for SimClock {
    fn spawn_node(
        self,
        config: NodeConfig,
        net: N,
    ) -> impl Future<Output = Result<(Node, NodeEvents), NodeError>> + Send {
        spawn_with_tls(config, net, self, LinkTls::default())
    }
}

/// The native driver's sockets and tasks.
pub(crate) struct NativeIo<N: Net, C: Clock> {
    net: N,
    clock: C,
    io: IoConfig,
    tcp_listener: Option<N::TcpListener>,
    ws_listener: Option<N::TcpListener>,
    /// The ingress the node's served links come from, until it starts.
    ingress: Option<LinkIngress<N>>,
    /// The node's place in that ingress, while it runs.
    registration: Option<Registration<N>>,
    /// The WebRTC sockets' tasks, spawned when the loop starts.
    udp_tasks: Vec<UdpTasks<N>>,
    webrtc: WebRtcConfig,
    /// The next UDP socket's id.
    next_socket: usize,
    /// STUN servers to resolve, and how often.
    stun: Option<(Vec<StunServer>, std::time::Duration)>,
    /// Has them resolved again now.
    stun_wake: Arc<Notify>,
    /// The modelled channels' driver, spawned when the loop starts, on a
    /// net that models data channels.
    model_rtc: Option<model_rtc::ModelRtc<N>>,
    /// The accept loops, UDP readers and the STUN resolver, aborted at
    /// shutdown. (UDP writers end when the state drops their queues, after
    /// sending the last datagrams.)
    tasks: Vec<AbortHandle>,
}

impl<N: Net, C: Clock> NativeIo<N, C> {
    /// Binds the listeners and the WebRTC sockets.
    async fn bind(
        config: &NodeConfig,
        net: N,
        clock: C,
        tls: LinkTls,
        served: Option<Served<N>>,
    ) -> Result<(NodeSetup, NativeIo<N, C>), NodeError> {
        let profile_key = config.profile_public_key()?;
        let tcp_listener = match &config.tcp_listen {
            Some(a) => Some(net.tcp_bind(a.clone()).await?),
            None => None,
        };
        let ws_listener = match &config.ws_listen {
            Some(a) => Some(net.tcp_bind(a.clone()).await?),
            None => None,
        };
        let tcp_addr = tcp_listener
            .as_ref()
            .map(|l| net.tcp_listener_addr(l))
            .transpose()?;
        let (ws_addr, ws_secure, ingress) = match served {
            Some(s) => (Some(s.addr), s.secure, Some(s.ingress)),
            None => {
                let addr = ws_listener
                    .as_ref()
                    .map(|l| net.tcp_listener_addr(l))
                    .transpose()?;
                (addr, tls.server.is_some(), None)
            }
        };

        // A URI that can't be formatted (an unspecified listen address
        // without a public address) isn't advertised.
        let host_ip = config
            .public_ip
            .map(|ip| ip.to_string())
            .unwrap_or_default();
        let unadvertised = |listener: &str, addr: SocketAddr, e: TcpError| {
            tracing::warn!(
                listener,
                %addr,
                error = %e,
                "the listener's links have no URI to advertise: give it a public IP or hostname",
            );
        };
        let tcp_uri = tcp_addr.and_then(|a| {
            format_tcp_uri(&a.to_string(), &host_ip, &profile_key)
                .map_err(|e| unadvertised("tcp", a, e))
                .ok()
        });
        let ws_uri = ws_addr.and_then(|a| {
            let public_hostname = if config.ws_public_hostname.is_empty() {
                host_ip.clone()
            } else {
                config.ws_public_hostname.clone()
            };
            let addr = WsListenAddress {
                address: a.to_string(),
                public_hostname,
                public_port: config.ws_public_port,
                secure: ws_secure,
            };
            format_ws_uri(&addr, &profile_key)
                .map_err(|e| unadvertised("ws", a, e))
                .ok()
        });

        let (rtc, udp_tasks, stun, model_rtc) = if !config.webrtc.enabled {
            (None, Vec::new(), None, None)
        } else if net.models_channels() {
            let (factory, model) = model_rtc::bind(&net, config).await?;
            (Some(factory), Vec::new(), None, Some(model))
        } else {
            let (setup, udp_tasks) = bind_webrtc(&net, config).await?;
            let servers = setup.config.stun_servers();
            let refresh = config.webrtc.stun_refresh.to_std().unwrap_or_default();
            let stun = (!servers.is_empty()).then_some((servers, refresh));
            let factory: RtcFactory =
                Box::new(move |now, rng| Box::new(NativeRtc::new(setup, now, rng)));
            (Some(factory), udp_tasks, stun, None)
        };
        let io = IoConfig {
            tcp: config.tcp,
            tcp_socket: config.tcp_socket.clone(),
            ws: config.ws,
            dial_timeout: config.dial_timeout,
            profile_key,
            tls,
        };
        Ok((
            NodeSetup {
                interfaces: NATIVE_INTERFACES,
                tcp_addr,
                ws_addr,
                tcp_uri,
                ws_uri,
                rtc,
                reads_unsent: net.reads_unsent(),
            },
            NativeIo {
                net,
                clock,
                io,
                tcp_listener,
                ws_listener,
                ingress,
                registration: None,
                next_socket: udp_tasks.len(),
                udp_tasks,
                webrtc: config.webrtc.clone(),
                stun,
                stun_wake: Arc::new(Notify::new()),
                model_rtc,
                tasks: Vec::new(),
            },
        ))
    }
}

/// Spawns a UDP socket's reader, then its writer; the reader's handle.
fn spawn_udp<N: Net, C: Clock>(
    net: &N,
    clock: &C,
    t: UdpTasks<N>,
    inputs: &Inputs<Transport<N>>,
) -> AbortHandle {
    let reader = udp::reader(
        net.clone(),
        clock.clone(),
        t.socket,
        t.sock.clone(),
        t.free_rx,
        inputs.clone(),
    );
    let h = tokio::spawn(udp::until_gone(t.gone, reader));
    tokio::spawn(udp::writer(net.clone(), t.sock, t.send_rx));
    h.abort_handle()
}

fn abort_guard(h: AbortHandle) -> TaskGuard {
    TaskGuard::new(move || h.abort())
}

impl<N: Net, C: Clock> NodeIo for NativeIo<N, C> {
    type Transport = Transport<N>;
    type Sleep = Sleep;

    fn now(&self) -> Time {
        self.clock.now()
    }

    fn precise_now(&self) -> Time {
        self.clock.precise_now()
    }

    fn new_sleep(&self) -> Sleep {
        tokio::time::sleep_until(tokio::time::Instant::now())
    }

    fn reset_sleep(&self, sleep: Pin<&mut Sleep>, t: Time) {
        sleep.reset(self.clock.deadline(t));
    }

    fn yield_now(&self) -> impl Future<Output = ()> {
        tokio::task::yield_now()
    }

    /// The accept loops, then each UDP socket's reader and writer, then
    /// the STUN resolver; on a net that models data channels, the
    /// modelled channels' driver in place of the UDP tasks.
    fn start(&mut self, inputs: &Inputs<Transport<N>>) {
        if let Some(l) = self.tcp_listener.take() {
            let h = tokio::spawn(transport::tcp_accept_loop(
                self.net.clone(),
                self.clock.clone(),
                l,
                self.io.clone(),
                inputs.clone(),
            ));
            self.tasks.push(h.abort_handle());
        }
        if let Some(l) = self.ws_listener.take() {
            let h = tokio::spawn(transport::ws_accept_loop(
                self.net.clone(),
                l,
                self.io.clone(),
                inputs.clone(),
            ));
            self.tasks.push(h.abort_handle());
        }
        if let Some(ingress) = self.ingress.take() {
            self.registration =
                Some(ingress.register(self.net.clone(), self.io.clone(), inputs.clone()));
        }
        for t in std::mem::take(&mut self.udp_tasks) {
            let reader = spawn_udp(&self.net, &self.clock, t, inputs);
            self.tasks.push(reader);
        }
        if let Some(m) = self.model_rtc.take() {
            let h = tokio::spawn(model_rtc::run(self.net.clone(), m, inputs.clone()));
            self.tasks.push(h.abort_handle());
        }
        if let Some((servers, refresh)) = self.stun.take() {
            let net = self.net.clone();
            let resolve = move |host, port| {
                let net = net.clone();
                async move { net.resolve(host, port).await }
            };
            let h = tokio::spawn(udp::stun_resolver(
                resolve,
                servers,
                refresh,
                self.stun_wake.clone(),
                inputs.clone(),
            ));
            self.tasks.push(h.abort_handle());
        }
    }

    fn dial(&mut self, dial: DialId, target: DialTarget, inputs: &Inputs<Transport<N>>) {
        tokio::spawn(transport::dial(
            self.net.clone(),
            dial,
            target,
            self.io.clone(),
            inputs.clone(),
        ));
    }

    fn bind_udp(
        &mut self,
        addrs: Vec<SocketAddr>,
        inputs: &Inputs<Transport<N>>,
    ) -> Result<(), NodeError> {
        let first = self.next_socket;
        self.next_socket += addrs.len();
        let (net, clock) = (self.net.clone(), self.clock.clone());
        let (webrtc, inputs) = (self.webrtc.clone(), inputs.clone());
        tokio::spawn(async move {
            let (mut ios, mut tasks) = (Vec::new(), Vec::new());
            for (id, addr) in (first..).zip(addrs) {
                match bind_socket(&net, &webrtc, id, addr.to_string()).await {
                    Ok((io, task)) => {
                        ios.push(io);
                        tasks.push(task);
                    }
                    Err(e) => {
                        // The change's other sockets are free again before
                        // its caller hears of it.
                        drop((ios, tasks));
                        let _ = inputs.send(Input::UdpBound(Err(e))).await;
                        return;
                    }
                }
            }
            if inputs.send(Input::UdpBound(Ok(ios))).await.is_err() {
                return;
            }
            // Each reader ends with its `UdpIo`.
            for t in tasks {
                spawn_udp(&net, &clock, t, &inputs);
            }
        });
        Ok(())
    }

    fn refresh_stun(&mut self) {
        self.stun_wake.notify_one();
    }

    fn spawn_link(
        &mut self,
        link: LinkKey,
        transport: Transport<N>,
        channels: LinkChannels<Transport<N>>,
    ) -> LinkTasks {
        let LinkChannels {
            read_free,
            writes,
            inputs,
            probe,
            log,
        } = channels;
        let log = LinkTap::new(link, log);
        let mut idle_ok = None;
        let mut link_probe = None;
        let reader = match transport {
            Transport::Channel(stream) => {
                if probe {
                    link_probe = self.net.link_probe(&stream, false);
                }
                if let Some((id, sink)) = log.parts() {
                    self.net.log_link(&stream, id, sink);
                }
                let (r, w) = tokio::io::split(stream);
                let reader = tokio::spawn(link::stream_reader(
                    link,
                    r,
                    self.clock.clone(),
                    read_free,
                    inputs.clone(),
                    strims_base::time::Duration::ZERO,
                    IdleOk::default(),
                    log.clone(),
                ));
                // The net's channel logs its own holds.
                tokio::spawn(link::stream_writer(
                    link,
                    w,
                    writes,
                    inputs,
                    strims_base::time::Duration::ZERO,
                    log,
                    None,
                ));
                reader
            }
            Transport::Tcp(stream) => {
                if probe {
                    link_probe = self.net.link_probe(&stream, false);
                }
                if let Some((id, sink)) = log.parts() {
                    self.net.log_link(&stream, id, sink);
                }
                let (r, w) = tokio::io::split(stream);
                let flag = IdleOk::default();
                idle_ok = Some(flag.clone());
                let reader = tokio::spawn(link::stream_reader(
                    link,
                    r,
                    self.clock.clone(),
                    read_free,
                    inputs.clone(),
                    self.io.tcp.read_timeout,
                    flag,
                    log.clone(),
                ));
                tokio::spawn(link::stream_writer(
                    link,
                    w,
                    writes,
                    inputs,
                    self.io.tcp.write_timeout,
                    log,
                    Some(WriteWait::Notsent),
                ));
                reader
            }
            Transport::Ws(ws) => {
                if probe {
                    link_probe = self.net.link_probe(ws.get_ref(), true);
                }
                self.spawn_ws(link, *ws, read_free, writes, inputs, log)
            }
            Transport::Wss(ws) => {
                if probe {
                    link_probe = self.net.link_probe(ws.get_ref().get_ref().0, true);
                }
                self.spawn_ws(link, *ws, read_free, writes, inputs, log)
            }
        };
        LinkTasks {
            reader: abort_guard(reader.abort_handle()),
            idle_ok,
            probe: link_probe,
        }
    }

    fn stop(&mut self) {
        self.registration = None;
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }

    fn setup_cost(&self, step: SetupStep) -> Duration {
        self.net.setup_cost(step)
    }

    fn busy(&self, d: Duration) -> impl Future<Output = ()> {
        self.net.setup_wait(d)
    }
}

impl<N: Net, C: Clock> NativeIo<N, C> {
    /// A WebSocket link's reader and writer tasks; the reader's handle.
    fn spawn_ws<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
        &self,
        link: LinkKey,
        ws: WebSocketStream<S>,
        read_free: mpsc::Receiver<Vec<u8>>,
        writes: mpsc::Receiver<Vec<u8>>,
        inputs: Inputs<Transport<N>>,
        log: LinkTap,
    ) -> JoinHandle<()> {
        let (sink, stream) = ws.split();
        let reader = tokio::spawn(link::ws_reader(
            link,
            stream,
            self.clock.clone(),
            read_free,
            inputs.clone(),
            self.io.ws.read_timeout,
            log.clone(),
        ));
        tokio::spawn(link::ws_writer(
            link,
            sink,
            writes,
            inputs,
            self.io.ws.write_timeout,
            self.io.ws.ping_interval,
            log,
        ));
        reader
    }
}
