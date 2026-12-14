// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";

import { WIRELESS_CHANGED } from "./airplay";
import { Feed, parseBatch } from "./feed";
import { SinkMode, TrackInfo, WindowMessage, WorkerMessage } from "./protocol";
import { registeredPlayers } from "./registry";
import { cueTrack } from "./textTracks";
import { FakeCue, FakeTextTrack, FakeTextVideo } from "./textTracks.test";
import { TICK_MS, UnitsPlayer, WINDOW_BYTES } from "./units";

// A player worker that keeps what the window posts it.
class FakeWorker {
  posted: { message: WindowMessage; transfer: Transferable[] }[] = [];
  terminated = false;
  onmessage: ((e: { data: WorkerMessage }) => void) | null = null;
  onerror: ((e: { message: string }) => void) | null = null;

  postMessage(message: WindowMessage, transfer: Transferable[] = []): void {
    this.posted.push({ message, transfer });
  }

  terminate(): void {
    this.terminated = true;
  }

  send(data: WorkerMessage): void {
    this.onmessage({ data });
  }

  messages(): WindowMessage[] {
    return this.posted.map((p) => p.message);
  }
}

class FakeVideo extends FakeTextVideo {
  webkitCurrentPlaybackTargetIsWireless = false;
  currentTime = 0;
  buffered = { length: 0, start: () => 0, end: () => 0 };
  paused = true;
  seeking = false;
  readyState = 0;
  playbackRate = 1;
  videoWidth = 0;
  videoHeight = 0;
  error: MediaError | null = null;
  disableRemotePlayback = false;
}

const globals = globalThis as unknown as Record<string, unknown>;

// A player whose MediaSource lives in its worker, and its workers.
const player = (feed?: (port: MessagePort, replaces: Feed | null) => Feed) => {
  const workers: FakeWorker[] = [];
  const video = new FakeVideo();
  const p = new UnitsPlayer(
    video as unknown as HTMLVideoElement,
    { attach: () => undefined, feed },
    () => {
      const w = new FakeWorker();
      workers.push(w);
      return w as unknown as Worker;
    }
  );
  return { p, video, workers };
};

// A feed opener that keeps what it's asked.
const feeds = () => {
  const opened: { port: MessagePort; replaces: Feed | null; feed: Feed; closes: number }[] = [];
  const open = (port: MessagePort, replaces: Feed | null): Feed => {
    const entry: (typeof opened)[number] = { port, replaces, feed: null, closes: 0 };
    entry.feed = { id: opened.length + 1, close: () => entry.closes++ };
    opened.push(entry);
    return entry.feed;
  };
  return { opened, open };
};

const tick = () => new Promise((r) => setTimeout(r, 0));

// The Data messages of the window's batches to `worker`.
const pushed = (worker: FakeWorker) =>
  worker
    .messages()
    .filter((m) => m.type === "data")
    .map((m) => {
      const b = parseBatch((m as { batch: ArrayBuffer }).batch);
      assert.ok(typeof b !== "string" && b.kind === "data");
      // Big messages by their length.
      return b.messages.map((d) => [
        d.data.byteLength > 64 ? d.data.byteLength : Array.from(d.data),
        d.segmentEnd,
        d.discontinuity,
      ]);
    });

describe("UnitsPlayer", () => {
  before(() => {
    globals.window = globalThis;
    globals.MediaSource = { canConstructInDedicatedWorker: true };
    globals.HTMLMediaElement = { HAVE_FUTURE_DATA: 3 };
    globals.VTTCue = FakeCue;
  });

  after(() => {
    delete globals.window;
    delete globals.MediaSource;
    delete globals.HTMLMediaElement;
    delete globals.VTTCue;
  });

  it("shows the worker's cues on the video's text tracks until its MediaSource goes", () => {
    const { p, video, workers } = player();
    const v = video as unknown as HTMLVideoElement;
    workers[0].send({
      type: "outputs",
      at: 0,
      messages: 0,
      bytes: 0,
      outputs: [
        { type: "cue", id: 4, kind: "subtitles", start: 1, end: 3, text: "hello" },
        { type: "cue", id: 5, kind: "captions", start: 2, end: 18, text: "CC" },
        { type: "cueEnd", id: 4, end: 2.5 },
      ],
    });
    const list = (k: "subtitles" | "captions") =>
      (cueTrack(v, k) as unknown as FakeTextTrack).list.map((c) => [
        c.startTime,
        c.endTime,
        c.text,
      ]);
    assert.deepStrictEqual(list("subtitles"), [[1, 2.5, "hello"]]);
    assert.deepStrictEqual(list("captions"), [[2, 18, "CC"]]);
    workers[0].onerror({ message: "boom" });
    assert.deepStrictEqual(list("subtitles"), []);
    assert.deepStrictEqual(list("captions"), []);
    p.destroy();
  });

  it("opens a feed for its worker and hands the worker the feed's other port", () => {
    const f = feeds();
    const { p, workers } = player(f.open);
    assert.strictEqual(f.opened.length, 1);
    assert.strictEqual(f.opened[0].replaces, null);
    const [{ message, transfer }] = workers[0].posted;
    assert.strictEqual(message.type, "open");
    // strictEqual narrows the message to the open one.
    const open = message;
    assert.strictEqual(open.mode, SinkMode.Worker);
    assert.ok(open.feed instanceof MessagePort);
    assert.notStrictEqual(open.feed, f.opened[0].port);
    assert.deepStrictEqual(transfer, [open.feed]);
    p.push(new Uint8Array([1]), true, false);
    assert.strictEqual(workers[0].posted.length, 1, "a fed player takes no pushes");
    p.destroy();
    f.opened[0].port.close();
    open.feed.close();
  });

  it("gives a restarted worker a feed that takes over from the last, and closes the last on destroy", () => {
    const f = feeds();
    const { p, workers } = player(f.open);
    workers[0].onerror({ message: "boom" });
    assert.ok(workers[0].terminated);
    assert.strictEqual(workers.length, 2);
    assert.strictEqual(f.opened.length, 2);
    assert.strictEqual(f.opened[1].replaces, f.opened[0].feed);
    assert.strictEqual(f.opened[0].closes, 0, "the new feed closes the old one itself");
    p.destroy();
    assert.deepStrictEqual(
      f.opened.map((o) => o.closes),
      [0, 1]
    );
    for (const o of f.opened) o.port.close();
    for (const w of workers) (w.posted[0].message as { feed: MessagePort }).feed.close();
  });

  it("is registered until destroyed, and not at all when its constructor throws", () => {
    const { p } = player();
    assert.ok(registeredPlayers().includes(p));
    p.destroy();
    assert.ok(!registeredPlayers().includes(p));
    const before = registeredPlayers().length;
    assert.throws(
      () =>
        new UnitsPlayer(new FakeVideo() as unknown as HTMLVideoElement, {}, () => {
          throw new Error("no workers");
        }),
      /no workers/
    );
    assert.strictEqual(registeredPlayers().length, before);
  });

  it("reports the codecs of the stream's latest init, and the video's picture size", () => {
    const { p, video, workers } = player();
    const init = (tracks: TrackInfo[]): WorkerMessage => ({
      type: "outputs",
      at: 0,
      messages: 0,
      bytes: 0,
      outputs: [{ type: "init", mime: "video/mp4", tracks, compatible: false }],
    });
    assert.deepStrictEqual(p.stats().codecs, { video: null, audio: null });
    workers[0].send(
      init([
        { id: 1, kind: "video", codec: "avc1.64001f", timescale: 90000, width: 1280, height: 720 },
        {
          id: 2,
          kind: "audio",
          codec: "mp4a.40.2",
          timescale: 48000,
          sampleRate: 48000,
          channels: 2,
        },
      ])
    );
    video.videoWidth = 1280;
    video.videoHeight = 720;
    const s = p.stats();
    assert.deepStrictEqual(
      [s.kind, s.codecs, s.width, s.height],
      ["units", { video: "avc1.64001f", audio: "mp4a.40.2" }, 1280, 720]
    );
    workers[0].send(
      init([
        { id: 2, kind: "audio", codec: "Opus", timescale: 48000, sampleRate: 48000, channels: 2 },
      ])
    );
    assert.deepStrictEqual(p.stats().codecs, { video: null, audio: "Opus" });
    p.destroy();
  });

  it("relays the worker's acks of a feed back to it, and counts what it fed", () => {
    const f = feeds();
    const { p, workers } = player(f.open);
    workers[0].send({ type: "consumed", batches: 3 });
    const sent = workers[0].messages();
    assert.deepStrictEqual(sent[sent.length - 1], { type: "ack", batches: 3 });
    workers[0].send({ type: "outputs", at: 1, outputs: [], messages: 5, bytes: 70 });
    const s = p.stats();
    assert.deepStrictEqual([s.messages, s.bytes], [5, 70]);
    p.destroy();
    f.opened[0].port.close();
    (workers[0].posted[0].message as { feed: MessagePort }).feed.close();
  });

  it("posts the messages pushed in one task as one batch", async () => {
    const { p, workers } = player();
    p.push(new Uint8Array([1, 2]), false, false);
    p.push(new Uint8Array([3]), true, false);
    p.push(new Uint8Array([4]), true, false);
    assert.deepStrictEqual(pushed(workers[0]), []);
    await tick();
    assert.deepStrictEqual(pushed(workers[0]), [
      [
        [[1, 2], false, false],
        [[3], true, false],
        [[4], true, false],
      ],
    ]);
    p.destroy();
  });

  it("drops pushes to the next whole record while the worker is behind, which goes with a discontinuity", async () => {
    const { p, workers } = player();
    p.push(new Uint8Array(WINDOW_BYTES), true, false);
    assert.strictEqual(pushed(workers[0]).length, 1, "a full batch goes at once");
    p.push(new Uint8Array([1]), false, false);
    await tick();
    workers[0].send({ type: "consumed", batches: 1 });
    p.push(new Uint8Array([2]), true, false);
    p.push(new Uint8Array([3]), true, false);
    await tick();
    const batches = pushed(workers[0]);
    assert.deepStrictEqual(batches.slice(1), [[[[3], true, true]]]);
    assert.strictEqual(p.stats().dropped, 1);
    p.destroy();
  });

  it("ends the stream after what was pushed", () => {
    const { p, workers } = player();
    p.push(new Uint8Array([1]), true, false);
    p.end();
    p.end();
    p.push(new Uint8Array([2]), true, false);
    assert.deepStrictEqual(
      workers[0].messages().map((m) => m.type),
      ["open", "data", "end"]
    );
    p.destroy();
  });

  it("goes on with the stream when media follows its end", () => {
    const { p, workers } = player();
    workers[0].send({
      type: "outputs",
      at: 0,
      outputs: [{ type: "end" }],
      messages: 0,
      bytes: 0,
    });
    workers[0].send({
      type: "outputs",
      at: 1,
      outputs: [{ type: "gap", track: 1, kind: "video", missing: 1 }],
      messages: 0,
      bytes: 0,
    });
    assert.ok(p.stats().ended, "no media yet");
    workers[0].send({
      type: "outputs",
      at: 2,
      outputs: [{ type: "media", units: [] }],
      messages: 0,
      bytes: 0,
    });
    assert.ok(!p.stats().ended);
    p.destroy();
  });

  it("resumes where a video that played out stopped once a later session's media is past it", async () => {
    const workers: FakeWorker[] = [];
    const video = new FakeVideo();
    let plays = 0;
    const p = new UnitsPlayer(
      video as unknown as HTMLVideoElement,
      { attach: () => undefined, play: () => void plays++ },
      () => {
        const w = new FakeWorker();
        workers.push(w);
        return w as unknown as Worker;
      }
    );
    const outputs = (type: "media" | "end"): WorkerMessage => ({
      type: "outputs",
      at: 1,
      outputs: [type === "end" ? { type } : { type, units: [] }],
      messages: 0,
      bytes: 0,
    });
    const ticks = () => new Promise((r) => setTimeout(r, TICK_MS + 50));
    workers[0].send(outputs("end"));
    video.currentTime = 6;
    video.paused = true;
    video.dispatchEvent(new Event("ended"));
    workers[0].send(outputs("media"));
    // Media up to 6.5 s: short of the target lag past where it stopped.
    video.buffered = { length: 1, start: () => 0, end: () => 6.5 };
    await ticks();
    assert.strictEqual(plays, 0);
    video.currentTime = 0;
    video.buffered = { length: 1, start: () => 0, end: () => 9 };
    await ticks();
    assert.strictEqual(plays, 1);
    assert.strictEqual(video.currentTime, 6, "it seeks back where it stopped first");
    p.destroy();
  });

  it("takes the end and the media of a later session in their order", () => {
    const { p, workers } = player();
    const outputs = (types: ("media" | "end")[]): WorkerMessage => ({
      type: "outputs",
      at: 1,
      outputs: types.map((type) => (type === "end" ? { type } : { type, units: [] })),
      messages: 0,
      bytes: 0,
    });
    workers[0].send(outputs(["media", "end"]));
    assert.ok(p.stats().ended, "the end after its media");
    workers[0].send(outputs(["end", "media"]));
    assert.ok(!p.stats().ended, "a later session's media after the end");
    p.destroy();
  });

  it("restarts no worker after an ended stream", () => {
    const { p, workers } = player();
    workers[0].send({
      type: "outputs",
      at: 0,
      outputs: [{ type: "end" }],
      messages: 0,
      bytes: 0,
    });
    assert.ok(p.stats().ended);
    workers[0].onerror({ message: "late" });
    assert.strictEqual(workers.length, 1);
    p.destroy();
  });

  describe("with an AirPlay source", () => {
    const HLS = "https://node.example/hls/a/b/index.m3u8";
    const urls: string[] = [];
    const stubbed = ["createObjectURL", "revokeObjectURL"];
    let saved: PropertyDescriptor[] = [];

    // A window ManagedMediaSource, which takes every type.
    class FakeManagedMediaSource extends EventTarget {
      static isTypeSupported = () => true;
    }

    before(() => {
      saved = stubbed.map((k) => Object.getOwnPropertyDescriptor(URL, k));
      URL.createObjectURL = () => {
        urls.push(`blob:${urls.length + 1}`);
        return urls[urls.length - 1];
      };
      URL.revokeObjectURL = () => undefined;
      globals.ManagedMediaSource = FakeManagedMediaSource;
      globals.WebKitPlaybackTargetAvailabilityEvent = class {};
    });

    after(() => {
      stubbed.forEach((k, i) => Object.defineProperty(URL, k, saved[i]));
      delete globals.ManagedMediaSource;
      delete globals.WebKitPlaybackTargetAvailabilityEvent;
    });

    // A player of the AirPlay source, and the attaches it asks for.
    const airPlayer = () => {
      const workers: FakeWorker[] = [];
      const attached: [unknown, string | undefined][] = [];
      const video = new FakeVideo();
      const p = new UnitsPlayer(
        video as unknown as HTMLVideoElement,
        { attach: (src, alternative) => attached.push([src, alternative]), airPlay: HLS },
        () => {
          const w = new FakeWorker();
          workers.push(w);
          return w as unknown as Worker;
        }
      );
      return { p, video, workers, attached };
    };

    const goWireless = (video: FakeVideo, wireless: boolean) => {
      video.webkitCurrentPlaybackTargetIsWireless = wireless;
      video.dispatchEvent(new Event(WIRELESS_CHANGED));
    };

    it("keeps its MediaSource in the window, the source its alternative, and remote playback on", () => {
      const { p, video, workers, attached } = airPlayer();
      const open = workers[0].messages()[0];
      assert.ok(open.type === "open");
      assert.strictEqual(open.mode, SinkMode.Window);
      assert.strictEqual(video.disableRemotePlayback, false);
      assert.deepStrictEqual(attached, [[urls[urls.length - 1], HLS]]);
      p.destroy();
    });

    it("stops while the video plays on a receiver, and takes the stream up again after", async () => {
      const { p, video, workers, attached } = airPlayer();
      p.push(new Uint8Array([1]), false, false);
      goWireless(video, true);
      assert.ok(workers[0].terminated);
      // The rest of the record in progress, and a whole one: dropped.
      p.push(new Uint8Array([2]), true, false);
      p.push(new Uint8Array([3]), true, false);
      await tick();
      assert.strictEqual(workers.length, 1);
      goWireless(video, false);
      assert.strictEqual(workers.length, 2);
      assert.strictEqual(attached.length, 2);
      assert.strictEqual(attached[1][1], HLS);
      p.push(new Uint8Array([4]), true, false);
      await tick();
      assert.deepStrictEqual(pushed(workers[1]), [[[[4], true, false]]]);
      assert.strictEqual(p.stats().restarts, 0);
      p.destroy();
    });

    it("plays as without one where the browser can't AirPlay", () => {
      delete globals.WebKitPlaybackTargetAvailabilityEvent;
      try {
        const { p, video, workers, attached } = airPlayer();
        const open = workers[0].messages()[0];
        assert.ok(open.type === "open");
        assert.strictEqual(open.mode, SinkMode.Worker);
        assert.strictEqual(video.disableRemotePlayback, true);
        assert.deepStrictEqual(attached, []);
        p.destroy();
      } finally {
        globals.WebKitPlaybackTargetAvailabilityEvent = class {};
      }
    });
  });
});
