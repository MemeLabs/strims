// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The window's side of a strims-wasm node. The node runs in a dedicated
// worker; the window hands it a port for the frontend RPC connection, a
// port for signalling and a port players' feeds open on, hosts its
// RTCPeerConnections and forwards visibility changes. The node's PSI
// sessions compute in a second worker, over a port between the two. The
// testbed's bare node writes its lines in a second worker too, the lines
// worker, which posts each line on a port whose messages the window takes
// as the node's own.

import { EventEmitter } from "events";

import { Feed, FeedOpener, FeedOptions, StreamRequest } from "../lib/media/feed";
import { IS_IOS } from "../lib/userAgent";

export interface WasmNodeOptions {
  /** A zap level: -1 debug, 0 info, 1 warn, 2 error. */
  logLevel: number;
  /** Allows dialing ws:// URIs. */
  allowInsecureWs: boolean;
  /** ICE server URLs, e.g. "stun:stun.example.com:3478". */
  iceServers: string[];
  /** Starts the bare node the browser link tests control. */
  e2e?: boolean;
  /** With `e2e`, starts the testbed's lines worker beside the node. */
  lines?: boolean;
}

/** The PSI worker's options. */
export type PsiWorkerOptions = Pick<WasmNodeOptions, "logLevel">;

/**
 * The one message the window sends each worker, with its ports transferred.
 * The node's worker gets `psi` when a PSI worker serves the other end. That
 * port carries the PSI sessions' keys and seeds, so it connects this page's
 * two workers and nothing else. It gets `feeds`, the port players' feeds
 * open on, which the testbed's bare node feeds its page's player on too.
 */
export type InitMessage =
  | {
      type: "init";
      role: "node";
      options: WasmNodeOptions;
      frontend: MessagePort;
      signal: MessagePort;
      psi?: MessagePort;
      feeds?: MessagePort;
      lines?: MessagePort;
    }
  | { type: "init"; role: "psi"; options: PsiWorkerOptions; port: MessagePort }
  | {
      type: "init";
      role: "lines";
      options: PsiWorkerOptions;
      port: MessagePort;
      out: MessagePort;
    };

/** What the PSI worker posts the window when it can't start. */
export type PsiWorkerMessage = { type: "fatal"; message: string };

/** Messages the worker sends on the signal port. Conn ids are JS-safe integers. */
export type WorkerSignal =
  | { type: "create"; conn: number; iceServers: string[]; gatherTimeoutMs: number }
  | { type: "describe"; conn: number; sdpType: "offer" | "answer" }
  | { type: "remote"; conn: number; description: string }
  | { type: "close"; conn: number }
  | { type: "fatal"; message: string }
  // A newer version of the program, in another page, has taken the store.
  | { type: "outdated" };

/** Messages the window sends on the signal port. */
export type WindowSignal =
  | { type: "channel"; conn: number; channel: RTCDataChannel }
  | { type: "local"; conn: number; description: string }
  | { type: "connected"; conn: number; maxMessageSize: number }
  | { type: "closed"; conn: number; reason: string }
  | { type: "visibility"; hidden: boolean; forceHUP: boolean };

/**
 * When the window did each part of a connection's signalling, in ms of the
 * host's clock (`performance.timeOrigin + performance.now()`): its
 * `create`; a `describe`'s arrival (`asked`), its start after the
 * connection's earlier operations, its offer or answer made (`created`),
 * applied (`set`) and gathered (`gathered`, as the local description is
 * posted); a `remote`'s arrival, start and its description applied.
 */
export type SignalTiming =
  | { step: "create"; conn: number; at: number }
  | {
      step: "describe";
      conn: number;
      sdpType: "offer" | "answer";
      asked: number;
      start: number;
      created: number;
      set: number;
      gathered: number;
    }
  | { step: "remote"; conn: number; asked: number; start: number; set: number };

/** What a page hooks into its node: the testbed's reads of its signalling. */
export interface WasmNodeHooks {
  onSignalTiming?: (t: SignalTiming) => void;
}

// The host's clock, in ms with the performance clock's precision.
const hostMs = () => performance.timeOrigin + performance.now();

/** What the window posts on the feeds port (crates/strims-wasm's feed module). */
export type FeedRequest =
  | ({ type: "open"; id: number; port: MessagePort; replaces?: number } & StreamRequest)
  | { type: "close"; id: number };

/** What the node posts on the feeds port: a feed ended, and why. */
export type FeedEvent = { type: "closed"; id: number; message: string };

/**
 * Opens players' feeds on the node's feeds port: a stream read from the
 * swarm and posted straight to a player worker's port. A feed that ends
 * of itself (its stream didn't open, failed or ended, or its port closed)
 * calls its `closed`; one closed by `close` or replaced doesn't.
 */
export class FeedHost implements FeedOpener {
  private nextId = 1;
  /** The feeds open, and what each calls when it ends of itself. */
  private live = new Map<number, ((message: string) => void) | undefined>();

  constructor(private readonly port: MessagePort) {
    port.onmessage = ({ data }: MessageEvent<FeedEvent>) => {
      if (data?.type !== "closed" || !this.live.has(data.id)) return;
      const closed = this.live.get(data.id);
      this.live.delete(data.id);
      closed?.(data.message);
    };
  }

  open(request: StreamRequest, port: MessagePort, { replaces, closed }: FeedOptions = {}): Feed {
    const id = this.nextId++;
    this.live.set(id, closed);
    // The node closes the replaced feed itself.
    if (replaces) this.live.delete(replaces.id);
    const { swarmUri, networkKeys, mimeType } = request;
    const message: FeedRequest = {
      type: "open",
      id,
      swarmUri,
      networkKeys,
      mimeType,
      port,
      replaces: replaces?.id,
    };
    this.port.postMessage(message, [port]);
    return {
      id,
      close: () => {
        if (!this.live.delete(id)) return;
        this.port.postMessage({ type: "close", id } satisfies FeedRequest);
      },
    };
  }

  // Closes the port; feeds open on it end with the node.
  shut(): void {
    this.port.onmessage = null;
    this.port.close();
    this.live.clear();
  }
}

/** Every live peer connection of every node, for the debugger. */
const peerConnections: RTCPeerConnection[] = [];
(window as unknown as DebugWindow).__strims_rtc_peer_connections__ = peerConnections;

/**
 * The frontend RPC connection. Each message on the port is one ArrayBuffer
 * of whole varint-delimited Calls. It emits `data` with a Uint8Array per
 * message, and `close` once the node is gone.
 */
export class PortBus extends EventEmitter {
  private closed = false;

  constructor(private port: MessagePort) {
    super();
    port.onmessage = ({ data }: MessageEvent<ArrayBuffer>) => {
      this.emit("data", new Uint8Array(data));
    };
  }

  // Sends one message. A view of a whole buffer is transferred, so its
  // buffer is the bus's afterwards; any other view is copied.
  write(data: Uint8Array): void {
    const { buffer } = data;
    if (
      buffer instanceof ArrayBuffer &&
      data.byteOffset === 0 &&
      data.byteLength === buffer.byteLength
    ) {
      this.port.postMessage(buffer, [buffer]);
    } else {
      const copy = data.slice().buffer;
      this.port.postMessage(copy, [copy]);
    }
  }

  // Closes the port and emits `close`, the first time it is called.
  shut(): void {
    if (this.closed) return;
    this.closed = true;
    this.port.onmessage = null;
    this.port.close();
    this.emit("close");
  }
}

// Resolves once ICE gathering completes, or after timeoutMs.
const gathered = (pc: RTCPeerConnection, timeoutMs: number) =>
  new Promise<void>((resolve) => {
    if (pc.iceGatheringState === "complete") {
      resolve();
      return;
    }
    const done = () => {
      clearTimeout(timer);
      pc.removeEventListener("icegatheringstatechange", onChange);
      resolve();
    };
    const onChange = () => {
      if (pc.iceGatheringState === "complete") done();
    };
    const timer = setTimeout(done, timeoutMs);
    pc.addEventListener("icegatheringstatechange", onChange);
  });

interface Peer {
  pc: RTCPeerConnection;
  gatherTimeoutMs: number;
  /** The connection's operations, which run in the order they arrive. */
  chain: Promise<void>;
  connected: boolean;
}

/** Hosts one node's peer connections and answers its signalling. */
class PeerHost {
  private peers = new Map<number, Peer>();

  constructor(
    private post: (msg: WindowSignal, transfer?: Transferable[]) => void,
    private timing?: (t: SignalTiming) => void
  ) {}

  handle(msg: WorkerSignal): void {
    switch (msg.type) {
      case "create":
        this.create(msg.conn, msg.iceServers, msg.gatherTimeoutMs);
        break;
      case "describe": {
        const asked = hostMs();
        this.enqueue(msg.conn, async ({ pc, gatherTimeoutMs }) => {
          const start = hostMs();
          const description =
            msg.sdpType === "offer" ? await pc.createOffer() : await pc.createAnswer();
          const created = hostMs();
          await pc.setLocalDescription(description);
          const set = hostMs();
          await gathered(pc, gatherTimeoutMs);
          this.timing?.({
            step: "describe",
            conn: msg.conn,
            sdpType: msg.sdpType,
            asked,
            start,
            created,
            set,
            gathered: hostMs(),
          });
          return {
            type: "local",
            conn: msg.conn,
            description: JSON.stringify(pc.localDescription),
          };
        });
        break;
      }
      case "remote": {
        const asked = hostMs();
        this.enqueue(msg.conn, async ({ pc }) => {
          const start = hostMs();
          await pc.setRemoteDescription(JSON.parse(msg.description) as RTCSessionDescriptionInit);
          this.timing?.({ step: "remote", conn: msg.conn, asked, start, set: hostMs() });
        });
        break;
      }
      case "close":
        this.enqueue(msg.conn, (peer) => {
          this.forget(msg.conn, peer);
          return Promise.resolve();
        });
        break;
    }
  }

  closeAll(): void {
    for (const [conn, peer] of this.peers) this.forget(conn, peer);
  }

  // Creates the connection and its negotiated channel, and transfers the
  // channel to the worker. A channel can be transferred only before it is
  // used and before the task that created it ends, so nothing here may await.
  private create(conn: number, iceServers: string[], gatherTimeoutMs: number) {
    const old = this.peers.get(conn);
    if (old) this.forget(conn, old);

    let pc: RTCPeerConnection;
    try {
      pc = new RTCPeerConnection({ iceServers: iceServers.map((urls) => ({ urls })) });
    } catch (e) {
      this.post({ type: "closed", conn, reason: String(e) });
      return;
    }
    const peer: Peer = { pc, gatherTimeoutMs, chain: Promise.resolve(), connected: false };
    this.peers.set(conn, peer);
    this.timing?.({ step: "create", conn, at: hostMs() });
    peerConnections.push(pc);
    pc.onconnectionstatechange = () => this.onConnectionStateChange(conn, peer);

    try {
      const channel = pc.createDataChannel("data", { negotiated: true, id: 1, ordered: true });
      this.post({ type: "channel", conn, channel }, [channel]);
    } catch (e) {
      this.fail(conn, peer, e);
    }
  }

  private onConnectionStateChange(conn: number, peer: Peer) {
    if (this.peers.get(conn) !== peer) return;
    const { pc } = peer;
    switch (pc.connectionState) {
      case "connected":
        if (!peer.connected) {
          peer.connected = true;
          this.post({ type: "connected", conn, maxMessageSize: pc.sctp?.maxMessageSize ?? 0 });
        }
        break;
      case "failed":
      case "closed":
        this.fail(conn, peer, `connection ${pc.connectionState}`);
        break;
    }
  }

  // Runs op after the connection's earlier operations, and posts what it
  // returns. A rejected operation closes the connection.
  private enqueue(conn: number, op: (peer: Peer) => Promise<WindowSignal | void>) {
    const peer = this.peers.get(conn);
    if (!peer) return;
    peer.chain = peer.chain
      .then(async () => {
        if (this.peers.get(conn) !== peer) return;
        const reply = await op(peer);
        if (reply && this.peers.get(conn) === peer) this.post(reply);
      })
      .catch((e) => this.fail(conn, peer, e));
  }

  // Closes the connection and tells the worker why, if it is still live.
  private fail(conn: number, peer: Peer, reason: unknown) {
    if (this.peers.get(conn) !== peer) return;
    this.forget(conn, peer);
    this.post({ type: "closed", conn, reason: String(reason) });
  }

  private forget(conn: number, peer: Peer) {
    if (this.peers.get(conn) === peer) this.peers.delete(conn);
    peer.pc.onconnectionstatechange = null;
    peer.pc.close();
    const i = peerConnections.indexOf(peer.pc);
    if (i !== -1) peerConnections.splice(i, 1);
  }
}

export interface WasmNode {
  bus: PortBus;
  /** Opens players' feeds. */
  feeds: FeedHost;
  /** Terminates the workers and closes the node's peer connections. */
  close(): void;
  /**
   * Resolves once a newer version of the program, in another page, has
   * taken the node's store. The node has closed by then.
   */
  outdated: Promise<void>;
}

// Every worker runs svc.worker.ts. It is constructed in one place, so webpack
// bundles it once.
const spawnWorker = (name: "svc" | "psi" | "lines") =>
  new Worker(/* webpackChunkName: "svc" */ new URL("./svc.worker.ts", import.meta.url), {
    type: "module",
    name,
  });

// Starts the worker that computes a node's PSI sessions, serving `port`.
// Without it the node's PSI sessions stall and its network control gives up
// on them, so a PSI worker that dies is logged and the node runs on.
const startPsiWorker = (logLevel: number, port: MessagePort): Worker => {
  const worker = spawnWorker("psi");
  const died = (message: string) => {
    // eslint-disable-next-line no-console
    console.error("strims-wasm psi worker:", message);
    worker.terminate();
  };
  worker.onerror = (e: ErrorEvent) => died(e.message || "failed to load");
  worker.onmessage = ({ data }: MessageEvent<PsiWorkerMessage>) => {
    if (data.type === "fatal") died(data.message);
  };
  worker.postMessage(
    { type: "init", role: "psi", options: { logLevel }, port } satisfies InitMessage,
    [port]
  );
  return worker;
};

// What the window emits on a node's bus when its lines worker dies.
const linesDied = (message: string): Uint8Array =>
  new TextEncoder().encode(JSON.stringify({ type: "error", command: "lines", message }));

// Starts the testbed's lines worker, which writes the lines whose parts the
// node posts on `port` and posts them on `out`. A lines worker that dies is
// logged and handed to `onDied`: the node's lines stop.
const startLinesWorker = (
  logLevel: number,
  port: MessagePort,
  out: MessagePort,
  onDied: (message: string) => void
): Worker => {
  const worker = spawnWorker("lines");
  const died = (message: string) => {
    // eslint-disable-next-line no-console
    console.error("strims-wasm lines worker:", message);
    worker.terminate();
    onDied(message);
  };
  worker.onerror = (e: ErrorEvent) => died(e.message || "failed to load");
  worker.onmessage = ({ data }: MessageEvent<PsiWorkerMessage>) => {
    if (data.type === "fatal") died(data.message);
  };
  worker.postMessage(
    { type: "init", role: "lines", options: { logLevel }, port, out } satisfies InitMessage,
    [port, out]
  );
  return worker;
};

// Starts a strims-wasm node in a new dedicated worker, and its PSI worker.
// The browser link tests' bare node runs no PSI, and gets no PSI worker; a
// testbed's (`lines`) gets a lines worker, whose lines its bus emits as the
// node's messages, and the worker's death as an error event of the node's
// (`command` `lines`), which ends the harness's run.
export const startWasmNode = (options: WasmNodeOptions, hooks: WasmNodeHooks = {}): WasmNode => {
  const worker = spawnWorker("svc");
  const psi = options.e2e ? undefined : new MessageChannel();
  const psiWorker = psi && startPsiWorker(options.logLevel, psi.port2);
  const frontend = new MessageChannel();
  const signal = new MessageChannel();
  const feedPorts = new MessageChannel();
  const feeds = new FeedHost(feedPorts.port1);
  const bus = new PortBus(frontend.port1);
  const lines = options.e2e && options.lines ? new MessageChannel() : undefined;
  const linesOut = lines && new MessageChannel();
  const linesWorker =
    lines &&
    linesOut &&
    startLinesWorker(options.logLevel, lines.port2, linesOut.port2, (message) =>
      bus.emit("data", linesDied(message))
    );
  if (linesOut) {
    linesOut.port1.onmessage = ({ data }: MessageEvent<ArrayBuffer>) =>
      bus.emit("data", new Uint8Array(data));
  }
  const peers = new PeerHost(
    (msg, transfer) => signal.port1.postMessage(msg, transfer ?? []),
    hooks.onSignalTiming
  );

  const onVisibilityChange = () =>
    signal.port1.postMessage({
      type: "visibility",
      hidden: document.hidden,
      // Locking the screen or backgrounding the tab or PWA on iOS kills open
      // sockets without reliably firing their close events or updating
      // readyState, so every socket is discarded on return.
      forceHUP: IS_IOS,
    } satisfies WindowSignal);
  document.addEventListener("visibilitychange", onVisibilityChange);

  const close = () => {
    document.removeEventListener("visibilitychange", onVisibilityChange);
    signal.port1.onmessage = null;
    signal.port1.close();
    worker.terminate();
    psiWorker?.terminate();
    if (linesOut) linesOut.port1.onmessage = null;
    linesWorker?.terminate();
    peers.closeAll();
    feeds.shut();
    bus.shut();
  };

  let markOutdated: () => void;
  const outdated = new Promise<void>((resolve) => {
    markOutdated = resolve;
  });

  signal.port1.onmessage = ({ data }: MessageEvent<WorkerSignal>) => {
    if (data.type === "fatal") {
      // eslint-disable-next-line no-console
      console.error("strims-wasm:", data.message);
      close();
      return;
    }
    if (data.type === "outdated") {
      // eslint-disable-next-line no-console
      console.warn("strims-wasm: a newer version in another page took the store");
      close();
      markOutdated();
      return;
    }
    peers.handle(data);
  };

  // An uncaught error leaves the instance unusable, and a worker that fails
  // to load never posts anything.
  worker.onerror = (e: ErrorEvent) => {
    // eslint-disable-next-line no-console
    console.error("strims-wasm worker:", e.message || "failed to load");
    close();
  };

  const ports = [frontend.port2, signal.port2];
  if (psi) ports.push(psi.port1);
  ports.push(feedPorts.port2);
  if (lines) ports.push(lines.port1);
  worker.postMessage(
    {
      type: "init",
      role: "node",
      options,
      frontend: frontend.port2,
      signal: signal.port2,
      psi: psi?.port1,
      feeds: feedPorts.port2,
      lines: lines?.port1,
    } satisfies InitMessage,
    ports
  );

  return { bus, feeds, close, outdated };
};
