// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { PlayerKind } from "../../lib/media/players";
import type { AnyPlayerStats } from "../../lib/media/registry";
import { Samples, Series, Timeline, keyedGauges, keyedRates } from "./series";

/** The page's players' stats at one time. */
export interface PlayerSample {
  /** Unix milliseconds. */
  time: number;
  players: { id: number; stats: AnyPlayerStats }[];
}

export const playerTimeline = (history: PlayerSample[]): Timeline => ({
  x: (i) => history[i].time / 1000,
  dt: (i) => (history[i].time - history[i - 1].time) / 1000,
});

// The x range of a chart: the window of the given length that ends at the
// latest sample.
export const playerTimeDomain = (history: PlayerSample[], seconds: number): [number, number] => {
  const end = history.length ? history[history.length - 1].time / 1000 : 0;
  return [end - seconds, end];
};

// The player's id, kind, and its sink or renderer.
export const playerLabel = (id: number, s: AnyPlayerStats): string =>
  s.kind === PlayerKind.Units
    ? `${id} baseline ${s.mode ?? "no MediaSource"}`
    : `${id} lowlatency ${s.renderer ?? "none"}`;

// Seconds buffered past the baseline's playback position, in its range.
export const bufferedAhead = (s: AnyPlayerStats): number | null => {
  if (s.kind !== PlayerKind.Units) {
    return null;
  }
  const range = s.buffered.find(([start, end]) => start <= s.currentTime && s.currentTime < end);
  return range ? range[1] - s.currentTime : 0;
};

export const playbackRate = (s: AnyPlayerStats): number =>
  s.kind === PlayerKind.Units ? s.playbackRate : s.rate;

type Value = (s: AnyPlayerStats) => number | null | undefined;

// Each sample's values by player, keyed by id and `name`.
const perPlayer = (history: PlayerSample[], value: Value, name?: string): Samples[] =>
  history.map(({ players }) => {
    const samples: Samples = new Map();
    for (const { id, stats } of players) {
      const v = value(stats);
      if (v !== null && v !== undefined) {
        const label = playerLabel(id, stats);
        samples.set(name ? `${id}/${name}` : `${id}`, {
          label: name ? `${label} ${name}` : label,
          value: v,
        });
      }
    }
    return samples;
  });

// Each player's value at each sample that has one; `name` tells apart
// several values of a player on one chart.
export const playerGauges = (history: PlayerSample[], value: Value, name?: string): Series[] =>
  keyedGauges(playerTimeline(history), perPlayer(history, value, name));

// Each player's counter's rate between consecutive samples.
export const playerRates = (history: PlayerSample[], value: Value): Series[] =>
  keyedRates(playerTimeline(history), perPlayer(history, value));

// Player `id`'s counter's rate per second over its latest samples up to
// `seconds` apart, since the counter last fell (a restarted worker counts
// from 0); null without two.
export const recentRate = (
  history: PlayerSample[],
  id: number,
  value: (s: AnyPlayerStats) => number,
  seconds = 5
): number | null => {
  let last: { time: number; v: number } | null = null;
  let first: { time: number; v: number } | null = null;
  for (let i = history.length - 1; i >= 0; i--) {
    const player = history[i].players.find((p) => p.id === id);
    if (!player) {
      if (last) break;
      continue;
    }
    const at = { time: history[i].time, v: value(player.stats) };
    if (!last) {
      last = at;
      continue;
    }
    if (last.time - at.time > seconds * 1000 || at.v > (first ?? last).v) {
      break;
    }
    first = at;
  }
  if (!last || !first || last.time === first.time) {
    return null;
  }
  return Math.max(0, (last.v - first.v) / ((last.time - first.time) / 1000));
};
