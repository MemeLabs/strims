// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The WebRTC interface's UDP sockets: one reader and one writer task per
//! socket, plus the STUN resolver.
//!
//! The tasks own nothing but the socket. Datagrams go to the node task
//! (`Input::Datagram`) in recycled buffers; the node task, which owns the
//! str0m endpoint, hands datagrams to send back over a bounded channel:
//!
//! ```text
//!   reader task --Datagram{buf}--> node --read_free_tx--> reader task
//!   node --send_tx (to, bytes)--> writer task --> socket
//! ```

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use strims_webrtc::stun::StunServer;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::clock::Clock;
use crate::link::{Input, with_timeout};
use crate::net::Net;

/// A pause after a failed receive that isn't a stale ICMP report, so a
/// broken socket doesn't spin.
const RECV_BACKOFF: StdDuration = StdDuration::from_millis(50);

/// How long one STUN server name may take to resolve.
const RESOLVE_TIMEOUT: strims_base::time::Duration = strims_base::time::Duration::from_secs(5);

/// How long a STUN server's failed lookup waits for the next: from the one,
/// doubling, to the other.
const RETRY_MIN: StdDuration = StdDuration::from_millis(500);
const RETRY_MAX: StdDuration = StdDuration::from_secs(30);

/// Reads datagrams into recycled buffers until aborted.
pub(crate) async fn reader<N: Net, C: Clock>(
    net: N,
    clock: C,
    socket: usize,
    sock: Arc<N::UdpSocket>,
    mut free: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input<N>>,
) {
    let mut spare: Option<Vec<u8>> = None;
    loop {
        let mut buf = match spare.take() {
            Some(b) => b,
            None => match free.recv().await {
                Some(b) => b,
                None => return,
            },
        };
        match net.udp_recv_from(&sock, &mut buf).await {
            Ok((len, from)) => {
                let msg = Input::Datagram {
                    socket,
                    buf,
                    len,
                    from,
                    read: clock.stamp(),
                };
                if input.send(msg).await.is_err() {
                    return;
                }
            }
            Err(e) => {
                // An ICMP error for an earlier send (Windows reports them on
                // the next receive) says nothing about this socket; retry
                // at once. Anything else waits a little.
                let stale = matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused
                );
                tracing::debug!(error = %e, socket, "udp receive");
                spare = Some(buf);
                if !stale {
                    tokio::time::sleep(RECV_BACKOFF).await;
                }
            }
        }
    }
}

/// Runs `reader` until the socket's [`UdpIo`](strims_node_core::UdpIo),
/// which holds the other end of `gone`, drops its guard.
pub(crate) async fn until_gone(gone: oneshot::Receiver<()>, reader: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        _ = gone => {}
        () = reader => {}
    }
}

/// Sends the node task's datagrams. Ends when the node drops the sender,
/// after the last queued datagram (a DTLS close_notify at shutdown).
pub(crate) async fn writer<N: Net>(
    net: N,
    sock: Arc<N::UdpSocket>,
    mut datagrams: mpsc::Receiver<(SocketAddr, Vec<u8>)>,
) {
    while let Some((to, data)) = datagrams.recv().await {
        if let Err(e) = net.udp_send_to(&sock, &data, to).await {
            // UDP is lossy anyway: ICE, DTLS and SCTP retransmit.
            tracing::trace!(error = %e, %to, "udp send");
        }
    }
}

/// Looks `server` up after `wait`: its place `i`, and its addresses unless
/// that failed.
async fn look_up<Fut>(
    resolve: &impl Fn(String, u16) -> Fut,
    server: &StunServer,
    i: usize,
    wait: StdDuration,
) -> (usize, Option<Vec<SocketAddr>>)
where
    Fut: Future<Output = std::io::Result<Vec<SocketAddr>>>,
{
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
    let host = &server.host;
    let found = match with_timeout(RESOLVE_TIMEOUT, resolve(host.clone(), server.port)).await {
        Some(Ok(found)) => Some(found).filter(|f| !f.is_empty()),
        Some(Err(e)) => {
            tracing::debug!(error = %e, %host, "stun server");
            None
        }
        None => {
            tracing::debug!(%host, "stun server: resolve timeout");
            None
        }
    };
    (i, found)
}

/// Resolves the STUN servers, each on its own schedule, and hands their
/// addresses to the node task as they change: now, at every `wake`, and
/// every `refresh` (never, if zero) after a success. A failure keeps the
/// server's last addresses and is retried soon.
pub(crate) async fn stun_resolver<N: Net, Fut>(
    resolve: impl Fn(String, u16) -> Fut,
    servers: Vec<StunServer>,
    refresh: StdDuration,
    wake: Arc<Notify>,
    input: mpsc::Sender<Input<N>>,
) where
    Fut: Future<Output = std::io::Result<Vec<SocketAddr>>>,
{
    /// A server's last addresses, and how long its next failure waits.
    struct Known {
        addrs: Vec<SocketAddr>,
        retry: StdDuration,
    }
    let mut known: Vec<Known> = servers
        .iter()
        .map(|_| Known {
            addrs: Vec::new(),
            retry: RETRY_MIN,
        })
        .collect();
    let look_up = |i, server, wait| look_up(&resolve, server, i, wait);
    let all = || {
        let now = |(i, s)| look_up(i, s, StdDuration::ZERO);
        servers.iter().enumerate().map(now)
    };
    let mut pending: FuturesUnordered<_> = all().collect();
    let mut sent: Vec<SocketAddr> = Vec::new();
    loop {
        let (i, found) = tokio::select! {
            biased;
            () = wake.notified() => {
                // Lookups in progress may be stuck on a network that's gone.
                pending = all().collect();
                for k in &mut known {
                    k.retry = RETRY_MIN;
                }
                continue;
            }
            Some(done) = pending.next() => done,
        };
        let (Some(k), Some(server)) = (known.get_mut(i), servers.get(i)) else {
            continue;
        };
        if let Some(addrs) = found {
            *k = Known {
                addrs,
                retry: RETRY_MIN,
            };
            if !refresh.is_zero() {
                pending.push(look_up(i, server, refresh));
            }
        } else {
            pending.push(look_up(i, server, k.retry));
            k.retry = (k.retry * 2).min(RETRY_MAX);
        }
        let mut addrs: Vec<SocketAddr> = Vec::new();
        for a in known.iter().flat_map(|k| &k.addrs) {
            if !addrs.contains(a) {
                addrs.push(*a);
            }
        }
        if addrs != sent {
            sent.clone_from(&addrs);
            if input.send(Input::StunServers(addrs)).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use tokio::time::Instant;

    use super::*;
    use crate::net::TokioNet;

    #[derive(Clone, Copy)]
    enum Answer {
        Addr(u8),
        Fail,
        Hang,
    }

    fn addr(n: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, n], 3478))
    }

    /// A resolver over scripted lookups, in paused time.
    struct Resolver {
        answers: Rc<RefCell<BTreeMap<&'static str, Answer>>>,
        /// Each lookup's name, and milliseconds since the start.
        lookups: Rc<RefCell<Vec<(String, u128)>>>,
        wake: Arc<Notify>,
        input: mpsc::Receiver<Input<TokioNet>>,
        /// The addresses the node has.
        has: Vec<SocketAddr>,
    }

    impl Resolver {
        fn start(refresh: StdDuration, answers: &[(&'static str, Answer)]) -> Resolver {
            let servers = answers
                .iter()
                .map(|(host, _)| StunServer {
                    host: (*host).to_owned(),
                    port: 3478,
                })
                .collect();
            let answers = Rc::new(RefCell::new(answers.iter().copied().collect()));
            let lookups = Rc::new(RefCell::new(Vec::new()));
            let wake = Arc::new(Notify::new());
            let (tx, input) = mpsc::channel(16);
            let start = Instant::now();
            let resolve = {
                let (answers, lookups) = (Rc::clone(&answers), Rc::clone(&lookups));
                move |host: String, _| {
                    let answers: &RefCell<BTreeMap<&str, Answer>> = &answers;
                    let answer = *answers.borrow().get(host.as_str()).unwrap();
                    let at = start.elapsed().as_millis();
                    lookups.borrow_mut().push((host, at));
                    async move {
                        match answer {
                            Answer::Addr(n) => Ok(vec![addr(n)]),
                            Answer::Fail => Err(std::io::ErrorKind::NotFound.into()),
                            Answer::Hang => std::future::pending().await,
                        }
                    }
                }
            };
            tokio::task::spawn_local(stun_resolver(resolve, servers, refresh, wake.clone(), tx));
            Resolver {
                answers,
                lookups,
                wake,
                input,
                has: Vec::new(),
            }
        }

        fn answer(&self, host: &'static str, answer: Answer) {
            self.answers.borrow_mut().insert(host, answer);
        }

        /// Runs for `d`, and returns when `host` was looked up meanwhile.
        async fn run(&mut self, d: StdDuration, host: &str) -> Vec<u128> {
            tokio::time::sleep(d).await;
            while let Ok(i) = self.input.try_recv() {
                if let Input::StunServers(addrs) = i {
                    self.has = addrs;
                }
            }
            let lookups = self.lookups.take();
            let of = lookups.into_iter().filter(|(h, _)| h == host);
            of.map(|(_, at)| at).collect()
        }
    }

    const SEC: StdDuration = StdDuration::from_secs(1);
    const REFRESH: StdDuration = StdDuration::from_secs(300);

    fn paused(test: impl Future<Output = ()>) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, test);
    }

    #[test]
    fn a_failure_is_retried_soon_and_a_success_after_the_refresh() {
        paused(async {
            let mut r = Resolver::start(REFRESH, &[("a", Answer::Fail), ("b", Answer::Addr(2))]);
            let at = r.run(100 * SEC, "a").await;
            let want = [0, 500, 1500, 3500, 7500, 15_500, 31_500, 61_500, 91_500];
            // Timers fire up to a millisecond late.
            let near = |(a, b): (&u128, &u128)| a.abs_diff(*b) < 20;
            assert!(
                at.len() == want.len() && at.iter().zip(&want).all(near),
                "{at:?}"
            );
            assert_eq!(r.has, [addr(2)]);

            r.answer("a", Answer::Addr(1));
            let at = r.run(200 * SEC + SEC / 2, "a").await;
            assert_eq!(at.len(), 1, "{at:?}");
            assert_eq!(r.has, [addr(1), addr(2)]);
            // `b` kept to its own refresh all along.
            assert_eq!(r.run(10 * SEC, "b").await, [] as [u128; 0]);
            assert_eq!(r.run(REFRESH, "b").await.len(), 1);
        });
    }

    #[test]
    fn a_failure_keeps_the_last_addresses() {
        paused(async {
            let mut r = Resolver::start(REFRESH, &[("a", Answer::Addr(1))]);
            r.run(SEC, "a").await;
            assert_eq!(r.has, [addr(1)]);
            r.answer("a", Answer::Fail);
            assert!(r.run(REFRESH + 10 * SEC, "a").await.len() > 1);
            assert_eq!(r.has, [addr(1)]);
            r.answer("a", Answer::Addr(3));
            r.run(30 * SEC, "a").await;
            assert_eq!(r.has, [addr(3)]);
        });
    }

    #[test]
    fn a_wake_abandons_a_lookup_that_hangs_and_resets_the_retries() {
        paused(async {
            let mut r = Resolver::start(REFRESH, &[("a", Answer::Fail)]);
            r.run(60 * SEC, "a").await;
            r.answer("a", Answer::Hang);
            // The retry at 61.5 s hangs for its 5 s.
            assert_eq!(r.run(3 * SEC, "a").await.len(), 1);
            r.answer("a", Answer::Fail);
            r.wake.notify_one();
            assert_eq!(r.run(SEC, "a").await.len(), 2, "at once, and 500 ms later");
            r.answer("a", Answer::Addr(1));
            r.wake.notify_one();
            assert_eq!(r.run(SEC / 10, "a").await.len(), 1);
            assert_eq!(r.has, [addr(1)]);
            // The lookup that hung and the retry that waited are gone: only
            // the last one's refresh follows.
            assert_eq!(r.run(REFRESH - SEC, "a").await, [] as [u128; 0]);
            assert_eq!(r.run(2 * SEC, "a").await.len(), 1);
        });
    }

    #[test]
    fn a_server_that_hangs_holds_up_no_other() {
        paused(async {
            let mut r = Resolver::start(REFRESH, &[("a", Answer::Hang), ("b", Answer::Addr(2))]);
            r.run(SEC / 10, "b").await;
            assert_eq!(r.has, [addr(2)]);
        });
    }

    #[test]
    fn without_a_refresh_failures_and_wakes_still_look_up() {
        paused(async {
            let mut r = Resolver::start(StdDuration::ZERO, &[("a", Answer::Fail)]);
            assert_eq!(r.run(SEC, "a").await.len(), 2);
            r.answer("a", Answer::Addr(1));
            assert_eq!(r.run(1000 * SEC, "a").await.len(), 1);
            r.answer("a", Answer::Addr(2));
            r.wake.notify_one();
            assert_eq!(r.run(1000 * SEC, "a").await.len(), 1);
            assert_eq!(r.has, [addr(2)]);
        });
    }
}
