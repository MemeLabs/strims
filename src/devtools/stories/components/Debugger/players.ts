// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { useLayoutEffect } from "react";

import type { PlayerSample } from "../../../../components/Debugger/players";
import { LowLatencyStats } from "../../../../lib/media/lowlatency/player";
import { Renderer } from "../../../../lib/media/lowlatency/protocol";
import { PlayerKind } from "../../../../lib/media/players";
import { SinkMode } from "../../../../lib/media/protocol";
import { RegisteredPlayer } from "../../../../lib/media/registry";
import { PlayerStats } from "../../../../lib/media/units";
import { FIXTURE_EPOCH } from "../../../storybook/fixtures";

// The Debugger stories' players: a baseline and a low-latency player whose
// stats at the i-th second of watching are functions of i, so charts draw
// the same lines each time.

// A wave around `base`, `amplitude` either side, `period` seconds long.
const wave = (i: number, base: number, amplitude: number, period: number) =>
  base + amplitude * Math.sin((2 * Math.PI * i) / period);

// A counter after `i` seconds growing at a wavy rate.
const counter = (i: number, base: number, amplitude: number, period: number) => {
  let total = 0;
  for (let j = 0; j <= i; j++) {
    total += wave(j, base, amplitude, period);
  }
  return Math.round(total);
};

// A 6 Mbit/s 1080p stream with a 2.3 s stall every 80 s.
export const baselineStats = (i: number): PlayerStats => {
  const stalls = Math.floor(i / 80);
  const currentTime = 40 + i;
  const ahead = wave(i, 0.7, 0.2, 13);
  return {
    kind: PlayerKind.Units,
    mode: SinkMode.Worker,
    codecs: { video: "avc1.640028", audio: "mp4a.40.2" },
    width: 1920,
    height: 1080,
    joined: true,
    joinTime: 0.84,
    lag: wave(i, 1.05, 0.12, 29),
    target: 0.9 + 0.25 * Math.pow(0.5, (i % 80) / 60),
    jitter: wave(i, 0.4, 0.04, 47),
    stalls,
    stallTime: +(stalls * 2.3).toFixed(1),
    stallSeeks: 0,
    seeks: 1 + stalls,
    holeJumps: 0,
    outages: Math.floor(i / 120),
    restarts: 0,
    messages: i * 30,
    bytes: counter(i, 750_000, 120_000, 17),
    gaps: 0,
    discontinuities: 0,
    timelineRestarts: 0,
    publishLag: Math.round(wave(i, 2100, 150, 29)),
    currentTime,
    buffered: [[currentTime - 30, currentTime + ahead]],
    playbackRate: i % 80 < 17 && i >= 80 ? 1.1 : 1,
    droppedFrames: Math.floor(i / 100),
    totalFrames: i * 60,
    dropped: 0,
    ended: false,
    error: null,
  };
};

// A 2.5 Mbit/s 720p stream at a low lag, played on a canvas.
export const lowLatencyStats = (i: number): LowLatencyStats => ({
  kind: PlayerKind.LowLatency,
  renderer: Renderer.Canvas,
  clock: "audio",
  silent: false,
  codecs: { video: "avc1.64001f", audio: "opus" },
  width: 1280,
  height: 720,
  joined: true,
  joinTime: 0.31,
  lag: wave(i, 0.32, 0.05, 23),
  target: 0.3,
  jitter: wave(i, 0.12, 0.02, 41),
  rate: i % 60 < 6 ? 1.02 : 1,
  stalls: Math.floor(i / 150),
  stallTime: +(Math.floor(i / 150) * 0.4).toFixed(1),
  skips: Math.floor(i / 200),
  outages: 0,
  gaps: 0,
  discontinuities: 0,
  timelineRestarts: 0,
  framesRendered: i * 30,
  framesDropped: Math.floor(i / 40),
  framesSkipped: 12,
  decoderErrors: 0,
  audioUnderruns: Math.floor(i / 150),
  audioQueued: Math.round(wave(i, 60, 15, 11)),
  avOffset: { p50: 4.1, p95: 11.6 },
  decodeMs: 3.2,
  renderLate: { p50: 1.4, p95: 6.3 },
  publishLag: Math.round(wave(i, 950, 60, 23)),
  busy: 0.18,
  ended: false,
  restarts: 0,
  messages: i * 30,
  bytes: counter(i, 310_000, 40_000, 19),
  dropped: 0,
  presented: i * 30,
  presentDelay: { p50: 16.4, p95: 24.9 },
  frameIntervals: { p50: 33.3, p95: 36.1, max: 81.2, long: 3 },
  postDelay: { p50: 0.4, p95: 1.1 },
  windowDropped: 0,
  droppedFrames: Math.floor(i / 40),
  totalFrames: i * 30,
  error: null,
});

export interface PlayerHistoryOptions {
  /** How many samples (default 240, a full history). */
  count?: number;
  /** Seconds after the first sample the low-latency player joins, or none. */
  lowLatencyFrom?: number | null;
  /** The baseline's error at the last sample. */
  error?: string;
}

// `count` samples a second apart, oldest first, the last at FIXTURE_EPOCH:
// a baseline player (1) since the first, and a low-latency one (2) later.
export const playerHistory = ({
  count = 240,
  lowLatencyFrom = 150,
  error,
}: PlayerHistoryOptions = {}): PlayerSample[] =>
  Array.from({ length: count }, (_, i) => {
    const baseline = baselineStats(i + 200);
    if (error && i === count - 1) {
      baseline.error = error;
    }
    const players: PlayerSample["players"] = [{ id: 1, stats: baseline }];
    if (lowLatencyFrom !== null && i >= lowLatencyFrom) {
      players.push({ id: 2, stats: lowLatencyStats(i - lowLatencyFrom) });
    }
    return { time: (Number(FIXTURE_EPOCH) - (count - 1 - i)) * 1000, players };
  });

// A player whose stats() is the next second's of `stats`, from `from`.
const fakePlayer = <S extends PlayerStats | LowLatencyStats>(
  stats: (i: number) => S,
  from: number
): RegisteredPlayer => {
  let i = from;
  return { stats: () => stats(i++) };
};

interface Registry {
  __strims_players__?: RegisteredPlayer[];
}

// Puts a baseline and a low-latency player on the page while mounted,
// putting back what was there; a layout effect, so the debugger's first
// sample has them.
export const useFakePlayers = (): void =>
  useLayoutEffect(() => {
    const w = window as Registry;
    const prev = w.__strims_players__;
    w.__strims_players__ = [fakePlayer(baselineStats, 200), fakePlayer(lowLatencyStats, 90)];
    return () => {
      w.__strims_players__ = prev;
    };
  }, []);
