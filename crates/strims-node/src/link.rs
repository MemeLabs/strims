// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Link I/O tasks: one reader and one writer per transport connection.
//!
//! They own the socket halves and nothing else. Buffers circulate between
//! them and the node task over the link's bounded channels
//! ([`LinkChannels`](strims_node_core::LinkChannels)) and are reused for
//! the link's lifetime:
//!
//! ```text
//!   reader task --Read{buf}--> node --read_free--> reader task
//!   node --writes{buf}--> writer task --WriteDone{buf}--> node
//! ```
//!
//! A link holds at most `read_buffers` read buffers and `write_buffers`
//! write buffers, so its memory is fixed. A slow socket keeps the write
//! buffers in its writer task; vnic's link buffer then fills and QoS stops
//! scheduling the link's writers (backpressure to the owners).
//!
//! A read waiting longer than the read timeout (an idle timeout, renewed
//! before every read) or a write taking longer than the write timeout
//! fails the link. WebSocket links also ping every `ping_interval`, and any
//! message, pongs included, renews the read deadline.
//!
//! An idle TCP link is silent unless its peer sends vnic keepalives. While
//! the node task marks a TCP link [`IdleOk`] (an established peer that
//! hasn't sent a keepalive), a read timeout re-arms and the link stays up;
//! TCP keepalive finds a dead peer.
//!
//! With the node's link log ([`LinkTap`]), a writer hands it each write as
//! it begins and as its transport takes its last byte, and whether the
//! transport held it; a reader, each read as it returns.

use std::future::Future;
use std::time::Duration as StdDuration;

use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use strims_base::time::Duration;
use strims_node_core::{IdleOk, LinkEvent, LinkTap, WriteWait};
use strims_vnic::PeerKey as LinkKey;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::clock::Clock;
use crate::net::Net;

/// A connected transport, ready for vnic.
///
/// TCP and WebSocket links are byte streams with their own I/O tasks.
/// WebRTC links have none: str0m is sans-IO, so its peer connections live
/// in the node task next to vnic (`rtc.rs`), and a data channel moves vnic
/// link bytes in-process. Datagrams go through one reader and one writer
/// task per UDP socket (`udp.rs`).
pub(crate) enum Transport<N: Net> {
    Tcp(N::TcpStream),
    /// A data channel the net models ([`crate::model_rtc`]): read and
    /// written as a browser's, with no timeout. A browser's channel writer
    /// waits for its buffered amount to fall however long that takes, and
    /// ICE and the connection's state end a dead channel.
    Channel(N::TcpStream),
    /// Boxed: tungstenite's state is large and a link is built once.
    Ws(Box<WebSocketStream<N::TcpStream>>),
    /// A WebSocket link over TLS: dialed `wss://`, or accepted by a
    /// listener with a certificate.
    Wss(Box<WebSocketStream<tokio_rustls::TlsStream<N::TcpStream>>>),
}

/// What the node task hears from the native transport tasks.
pub(crate) type Input<N> = strims_node_core::Input<Transport<N>>;

/// Runs `f` with a timeout; a non-positive duration means none. `None` on
/// timeout.
pub(crate) async fn with_timeout<F: Future>(d: Duration, f: F) -> Option<F::Output> {
    match d.to_std() {
        Some(d) if !d.is_zero() => tokio::time::timeout(d, f).await.ok(),
        _ => Some(f.await),
    }
}

/// Reads a byte stream (TCP) into recycled buffers, stamping each read by
/// `clock` as it returns. A read that times out while `idle_ok` is set is
/// retried (`read` is cancel safe).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream_reader<N: Net, C: Clock, R: AsyncRead + Unpin>(
    link: LinkKey,
    mut r: R,
    clock: C,
    mut free: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input<N>>,
    read_timeout: Duration,
    idle_ok: IdleOk,
    log: LinkTap,
) {
    let error = loop {
        let Some(mut buf) = free.recv().await else {
            return;
        };
        let res = loop {
            match with_timeout(read_timeout, r.read(&mut buf)).await {
                None if idle_ok.get() => {}
                res => break res,
            }
        };
        match res {
            None => break "read timeout".to_owned(),
            Some(Err(e)) => break e.to_string(),
            Some(Ok(0)) => break "connection closed".to_owned(),
            Some(Ok(len)) => {
                let read = clock.stamp();
                log.record(LinkEvent::Read(len));
                let msg = Input::Read {
                    link,
                    buf,
                    len,
                    read,
                };
                if input.send(msg).await.is_err() {
                    return;
                }
            }
        }
    };
    let _ = input.send(Input::LinkDown { link, error }).await;
}

/// Writes a byte stream (TCP). Ends with a shutdown (FIN) when the node
/// drops the link. A write its transport holds is logged as held for
/// `wait`, if given (a transport that logs its own holds gets none).
pub(crate) async fn stream_writer<N: Net, W: AsyncWrite + Unpin>(
    link: LinkKey,
    mut w: W,
    mut bufs: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input<N>>,
    write_timeout: Duration,
    log: LinkTap,
    wait: Option<WriteWait>,
) {
    while let Some(buf) = bufs.recv().await {
        let write = log.write(buf.len(), wait, w.write_all(&buf));
        let error = match with_timeout(write_timeout, write).await {
            Some(Ok(())) => None,
            Some(Err(e)) => Some(e.to_string()),
            None => Some("write timeout".to_owned()),
        };
        if let Some(error) = error {
            let _ = input.send(Input::LinkDown { link, error }).await;
            return;
        }
        if input.send(Input::WriteDone { link, buf }).await.is_err() {
            return;
        }
    }
    let _ = with_timeout(write_timeout, w.shutdown()).await;
}

/// Reads WebSocket binary messages and concatenates their payloads: the
/// link is a byte stream, and message boundaries need not match frames. A
/// message is stamped by `clock` once, as it is read, whatever its reads'
/// wait for buffers. A text message fails the link. Any message, pongs
/// included, renews the read deadline.
pub(crate) async fn ws_reader<N: Net, C: Clock, S: AsyncRead + AsyncWrite + Unpin>(
    link: LinkKey,
    mut stream: SplitStream<WebSocketStream<S>>,
    clock: C,
    mut free: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input<N>>,
    read_timeout: Duration,
    log: LinkTap,
) {
    let error = loop {
        let msg = match with_timeout(read_timeout, stream.next()).await {
            None => break "read timeout".to_owned(),
            Some(None) => break "connection closed".to_owned(),
            Some(Some(Err(e))) => break e.to_string(),
            Some(Some(Ok(m))) => m,
        };
        let read = clock.stamp();
        let data = match msg {
            Message::Binary(b) => b,
            Message::Text(_) => break "unexpected text message".to_owned(),
            Message::Close(_) => break "connection closed".to_owned(),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
        };
        let mut rest: &[u8] = &data;
        while !rest.is_empty() {
            let Some(mut buf) = free.recv().await else {
                return;
            };
            let len = buf.len().min(rest.len());
            let (head, tail) = rest.split_at(len);
            if let Some(dst) = buf.get_mut(..len) {
                dst.copy_from_slice(head);
            }
            rest = tail;
            log.record(LinkEvent::Read(len));
            let msg = Input::Read {
                link,
                buf,
                len,
                read,
            };
            if input.send(msg).await.is_err() {
                return;
            }
        }
    };
    let _ = input.send(Input::LinkDown { link, error }).await;
}

/// Writes each buffer as one binary message (at most one link MTU: several
/// frames, or part of one) and pings every `ping_interval`. Ends with a
/// close frame when the node drops the link.
pub(crate) async fn ws_writer<N: Net, S: AsyncRead + AsyncWrite + Unpin>(
    link: LinkKey,
    mut sink: SplitSink<WebSocketStream<S>, Message>,
    mut bufs: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input<N>>,
    write_timeout: Duration,
    ping_interval: Duration,
    log: LinkTap,
) {
    let mut ping = ping_interval.to_std().filter(|d| !d.is_zero()).map(|d| {
        let mut i = tokio::time::interval_at(tokio::time::Instant::now() + d, d);
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        i
    });
    loop {
        let next = tokio::select! {
            biased;
            buf = bufs.recv() => buf.map(|b| (Message::Binary(Bytes::copy_from_slice(&b)), Some(b))),
            () = tick(&mut ping) => Some((Message::Ping(Bytes::new()), None)),
        };
        let Some((msg, buf)) = next else {
            let _ = with_timeout(write_timeout, sink.close()).await;
            return;
        };
        let send = sink.send(msg);
        let sent = if let Some(b) = &buf {
            let send = log.write(b.len(), Some(WriteWait::Notsent), send);
            with_timeout(write_timeout, send).await
        } else {
            with_timeout(write_timeout, send).await
        };
        let error = match sent {
            Some(Ok(())) => None,
            Some(Err(e)) => Some(e.to_string()),
            None => Some("write timeout".to_owned()),
        };
        if let Some(error) = error {
            let _ = input.send(Input::LinkDown { link, error }).await;
            return;
        }
        if let Some(buf) = buf
            && input.send(Input::WriteDone { link, buf }).await.is_err()
        {
            return;
        }
    }
}

async fn tick(i: &mut Option<tokio::time::Interval>) {
    match i {
        Some(i) => {
            i.tick().await;
        }
        None => std::future::pending().await,
    }
}

/// The tungstenite limits for vnic links: messages and frames of at most
/// one WebSocket MTU, and no write batching (the writer flushes every
/// message).
pub(crate) fn ws_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .read_buffer_size(strims_vnic::ws::WS_MTU)
        .write_buffer_size(0)
        .max_message_size(Some(strims_vnic::ws::WS_MTU))
        .max_frame_size(Some(strims_vnic::ws::WS_MTU))
}

/// A short pause after a failed accept, so a listener error doesn't spin.
pub(crate) const ACCEPT_BACKOFF: StdDuration = StdDuration::from_millis(50);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use slotmap::KeyData;
    use strims_base::time::{Stamp, Time};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::clock::{SimClock, SystemClock};
    use crate::net::TokioNet;

    fn link() -> LinkKey {
        LinkKey::from(KeyData::from_ffi(1))
    }

    fn sim_clock() -> SimClock {
        SimClock::new(Time::from_unix_millis(1_700_000_000_000))
    }

    /// The next read's bytes and stamp, the buffer given back.
    async fn next_read(
        input: &mut mpsc::Receiver<Input<TokioNet>>,
        free: &mpsc::Sender<Vec<u8>>,
    ) -> (Vec<u8>, Stamp) {
        let Some(Input::Read { buf, len, read, .. }) = input.recv().await else {
            panic!("expected a read");
        };
        let data = buf.get(..len).unwrap().to_vec();
        free.try_send(buf).unwrap();
        (data, read)
    }

    /// Runs the simulated clock on by `us`, its tasks run before and after.
    async fn advance(us: u64) {
        for d in [0, us] {
            tokio::time::advance(StdDuration::from_micros(d)).await;
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        }
    }

    /// A read's stamp is the simulated time it returned at, between
    /// milliseconds too, however long it then waits for the node.
    #[tokio::test(start_paused = true)]
    async fn a_read_is_stamped_as_it_returns() {
        let (local, mut remote) = tokio::io::duplex(1024);
        let (free_tx, free_rx) = mpsc::channel(4);
        for _ in 0..3 {
            free_tx.try_send(vec![0; 64]).unwrap();
        }
        // The node takes nothing meanwhile, and its queue holds one read.
        let (input_tx, mut input) = mpsc::channel::<Input<TokioNet>>(1);
        let clock = sim_clock();
        tokio::spawn(stream_reader(
            link(),
            local,
            clock,
            free_rx,
            input_tx,
            Duration::ZERO,
            IdleOk::default(),
            LinkTap::default(),
        ));
        let mut at = Vec::new();
        for (byte, us) in [(1, 250), (2, 1_900)] {
            advance(us).await;
            remote.write_all(&[byte; 8]).await.unwrap();
            at.push(clock.stamp());
            advance(0).await;
        }
        advance(50_000).await;
        assert_eq!(at[1] - at[0], Duration::from_micros(1_900));
        for (byte, at) in [(1, at[0]), (2, at[1])] {
            assert_eq!(
                next_read(&mut input, &free_tx).await,
                (vec![byte; 8], at),
                "{byte}"
            );
        }
    }

    /// A WebSocket message's reads carry one stamp, its own, though the
    /// second waited for a buffer.
    #[tokio::test(start_paused = true)]
    async fn a_messages_reads_share_its_stamp() {
        use tokio_tungstenite::tungstenite::protocol::Role;

        let (local, remote) = tokio::io::duplex(1024);
        let ws = WebSocketStream::from_raw_socket(local, Role::Server, Some(ws_config())).await;
        let mut peer = WebSocketStream::from_raw_socket(remote, Role::Client, None).await;
        let (_sink, stream) = ws.split();
        let (free_tx, free_rx) = mpsc::channel(2);
        free_tx.try_send(vec![0; 64]).unwrap();
        let (input_tx, mut input) = mpsc::channel::<Input<TokioNet>>(4);
        let clock = sim_clock();
        tokio::spawn(ws_reader(
            link(),
            stream,
            clock,
            free_rx,
            input_tx,
            Duration::ZERO,
            LinkTap::default(),
        ));
        advance(300).await;
        let message = Message::Binary(Bytes::from(vec![7; 100]));
        peer.send(message).await.unwrap();
        let at = clock.stamp();
        // The second piece's buffer comes back 5 ms later.
        advance(5_000).await;
        for n in [64, 36] {
            let got = next_read(&mut input, &free_tx).await;
            assert_eq!(got, (vec![7; n], at));
            advance(5_000).await;
        }
    }

    /// The most bytes between the writer task's input and a reader that
    /// drains 4 KiB per millisecond (about 4 MB/s), when the node feeds the
    /// writer two buffers of `write` bytes as fast as it returns them, on
    /// a socket with this send-queue bound. Also returns the receiver's
    /// buffer size.
    #[cfg(target_os = "linux")]
    async fn slow_reader_in_flight(notsent_lowat: Option<u32>, write: usize) -> (usize, usize) {
        use std::sync::atomic::AtomicUsize;

        use strims_vnic::TcpOptions;

        use crate::config::TcpSocketConfig;

        const TOTAL: usize = 1 << 20;
        let listener =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        listener.set_recv_buffer_size(32 * 1024).unwrap();
        let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
        listener.bind(&any.into()).unwrap();
        listener.listen(1).unwrap();
        listener.set_nonblocking(true).unwrap();
        let listener = tokio::net::TcpListener::from_std(listener.into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let net = TokioNet;
        let (sender, accepted) = tokio::join!(net.tcp_connect(addr.to_string()), listener.accept());
        let sender = sender.unwrap();
        let (mut receiver, _) = accepted.unwrap();
        net.configure_tcp(&sender, &TcpOptions::default()).unwrap();
        let config = TcpSocketConfig {
            notsent_lowat,
            congestion: None,
        };
        assert_eq!(
            net.configure_tcp_send_queue(&sender, &config).unwrap(),
            notsent_lowat
        );
        let rcvbuf = socket2::SockRef::from(&receiver)
            .recv_buffer_size()
            .unwrap();

        let read = Arc::new(AtomicUsize::new(0));
        let reader = tokio::spawn({
            let read = read.clone();
            async move {
                let mut buf = vec![0u8; 4096];
                while read.load(Ordering::Relaxed) < TOTAL {
                    let n = receiver.read(&mut buf).await.unwrap();
                    assert!(n > 0, "closed early");
                    read.fetch_add(n, Ordering::Relaxed);
                    tokio::time::sleep(StdDuration::from_millis(1)).await;
                }
            }
        });

        let (_, w) = tokio::io::split(sender);
        let (write_tx, write_rx) = mpsc::channel(2);
        let (input_tx, mut input) = mpsc::channel::<Input<TokioNet>>(4);
        tokio::spawn(stream_writer(
            link(),
            w,
            write_rx,
            input_tx,
            Duration::from_secs(60),
            LinkTap::default(),
            None,
        ));
        let mut handed = 0;
        let mut max = 0;
        for _ in 0..2 {
            write_tx.send(vec![7u8; write]).await.unwrap();
            handed += write;
        }
        while handed < TOTAL {
            let Some(Input::WriteDone { buf, .. }) = input.recv().await else {
                panic!("writer failed");
            };
            max = max.max(handed - read.load(Ordering::Relaxed));
            write_tx.send(buf).await.unwrap();
            handed += write;
        }
        drop(write_tx);
        reader.await.unwrap();
        (max, rcvbuf)
    }

    /// With the default send-queue bound, a slow reader leaves only a few
    /// writes' worth of bytes between the writer and the receiver's
    /// buffer, so data waits in QoS. Without it, the kernel queues up to
    /// its send buffer (megabytes) in FIFO order.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_slow_reader_leaves_few_bytes_in_the_kernel() {
        use crate::config::DEFAULT_NOTSENT_LOWAT;

        let lowat = DEFAULT_NOTSENT_LOWAT as usize;
        let (bounded, rcvbuf) = slow_reader_in_flight(Some(DEFAULT_NOTSENT_LOWAT), lowat).await;
        let (unbounded, _) = slow_reader_in_flight(None, strims_vnic::tcp::TCP_MTU).await;
        // The receiver's buffer, the mark, a write past it, the writer's
        // two buffers, and a write's worth of slack.
        let limit = rcvbuf + 5 * lowat;
        eprintln!(
            "in flight to a 4 MB/s reader: {bounded} B with TCP_NOTSENT_LOWAT {lowat} \
             (limit {limit}, receive buffer {rcvbuf}), {unbounded} B without"
        );
        assert!(bounded <= limit, "{bounded} > {limit}");
        // A system-wide mark (net.ipv4.tcp_notsent_lowat) bounds the second
        // run too.
        let system = std::fs::read_to_string("/proc/sys/net/ipv4/tcp_notsent_lowat")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        if system >= 1 << 20 {
            assert!(unbounded > 2 * bounded, "{unbounded} vs {bounded}");
        }
    }

    /// A silent TCP link outlives its read timeout while `IdleOk` is set,
    /// still delivers bytes, and fails on the next timeout once cleared.
    #[tokio::test(start_paused = true)]
    async fn idle_ok_outwaits_the_read_timeout() {
        let (local, mut remote) = tokio::io::duplex(1024);
        let (free_tx, free_rx) = mpsc::channel(2);
        free_tx.try_send(vec![0; 64]).unwrap();
        let (input_tx, mut input) = mpsc::channel::<Input<TokioNet>>(4);
        let idle_ok = IdleOk::default();
        idle_ok.set(true);
        tokio::spawn(stream_reader(
            link(),
            local,
            SystemClock,
            free_rx,
            input_tx,
            Duration::from_secs(25),
            idle_ok.clone(),
            LinkTap::default(),
        ));

        // A minute of silence: nothing, not even a timeout.
        tokio::time::sleep(StdDuration::from_secs(60)).await;
        assert!(input.try_recv().is_err());
        remote.write_all(b"late").await.unwrap();
        match input.recv().await.unwrap() {
            Input::Read { buf, len, .. } => {
                assert_eq!(buf.get(..len), Some(&b"late"[..]));
                free_tx.try_send(buf).unwrap();
            }
            _ => panic!("expected a read"),
        }

        // Without the flag the next silence fails the link after 25 s.
        idle_ok.set(false);
        let started = tokio::time::Instant::now();
        match input.recv().await.unwrap() {
            Input::LinkDown { error, .. } => assert_eq!(error, "read timeout"),
            _ => panic!("expected the link to fail"),
        }
        assert_eq!(started.elapsed(), StdDuration::from_secs(25));
    }
}
