// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";

import type { LowLatencyStats } from "../../lib/media/lowlatency/player";
import { PlayerKind } from "../../lib/media/players";
import type { AnyPlayerStats } from "../../lib/media/registry";
import type { PlayerStats } from "../../lib/media/units";
import {
  PlayerSample,
  bufferedAhead,
  playbackRate,
  playerGauges,
  playerLabel,
  playerRates,
  recentRate,
} from "./players";

const T0 = 1700000000000;

const units = (s: Partial<PlayerStats> = {}): AnyPlayerStats =>
  ({
    kind: PlayerKind.Units,
    mode: "worker",
    buffered: [],
    currentTime: 0,
    playbackRate: 1,
    bytes: 0,
    lag: null,
    ...s,
  }) as PlayerStats;

const lowLatency = (s: Partial<LowLatencyStats> = {}): AnyPlayerStats =>
  ({
    kind: PlayerKind.LowLatency,
    renderer: "canvas",
    rate: 1,
    bytes: 0,
    lag: null,
    ...s,
  }) as LowLatencyStats;

// A sample at T0 + s seconds.
const at = (s: number, ...players: [number, AnyPlayerStats][]): PlayerSample => ({
  time: T0 + s * 1000,
  players: players.map(([id, stats]) => ({ id, stats })),
});

describe("debugger player series", () => {
  it("labels a player by its id, kind, and sink or renderer", () => {
    assert.strictEqual(playerLabel(1, units()), "1 baseline worker");
    assert.strictEqual(playerLabel(2, lowLatency()), "2 lowlatency canvas");
    assert.strictEqual(playerLabel(3, lowLatency({ renderer: null })), "3 lowlatency none");
    assert.strictEqual(playerLabel(4, units({ mode: null })), "4 baseline no MediaSource");
  });

  it("reads the baseline's buffer ahead in the range it plays, and none for lowlatency", () => {
    const buffered: [number, number][] = [
      [0, 4],
      [5, 9],
    ];
    assert.strictEqual(bufferedAhead(units({ buffered, currentTime: 6.5 })), 2.5);
    assert.strictEqual(bufferedAhead(units({ buffered, currentTime: 4.5 })), 0);
    assert.strictEqual(bufferedAhead(lowLatency()), null);
    assert.deepStrictEqual(
      [playbackRate(units({ playbackRate: 1.1 })), playbackRate(lowLatency({ rate: 0.98 }))],
      [1.1, 0.98]
    );
  });

  it("rates each player's counter between samples, a player that comes later on a line of its own", () => {
    const history = [
      at(0, [1, units({ bytes: 0 })]),
      at(1, [1, units({ bytes: 1000 })]),
      at(3, [1, units({ bytes: 5000 })], [2, lowLatency({ bytes: 100 })]),
      at(4, [1, units({ bytes: 6000 })], [2, lowLatency({ bytes: 700 })]),
    ];
    assert.deepStrictEqual(
      playerRates(history, (s) => s.bytes),
      [
        {
          key: "1",
          label: "1 baseline worker",
          points: [
            { x: T0 / 1000 + 1, y: 1000 },
            { x: T0 / 1000 + 3, y: 2000 },
            { x: T0 / 1000 + 4, y: 1000 },
          ],
        },
        { key: "2", label: "2 lowlatency canvas", points: [{ x: T0 / 1000 + 4, y: 600 }] },
      ]
    );
  });

  it("names several values of a player apart, skipping samples without one", () => {
    const history = [at(0, [1, units({ lag: null })]), at(1, [1, units({ lag: 1.5 })])];
    assert.deepStrictEqual(
      playerGauges(history, (s) => s.lag, "lag"),
      [{ key: "1/lag", label: "1 baseline worker lag", points: [{ x: T0 / 1000 + 1, y: 1.5 }] }]
    );
  });

  it("rates a counter over the player's latest samples within the window", () => {
    const history = [
      at(0, [1, units({ bytes: 0 })]),
      at(5, [1, units({ bytes: 9000 })]),
      at(6, [1, units({ bytes: 10000 })]),
      at(10, [1, units({ bytes: 14000 })]),
    ];
    // From 5 s to 10 s: 5000 B in 5 s.
    assert.strictEqual(
      recentRate(history, 1, (s) => s.bytes),
      1000
    );
    assert.strictEqual(
      recentRate(history.slice(0, 1), 1, (s) => s.bytes),
      null
    );
    assert.strictEqual(
      recentRate(history, 2, (s) => s.bytes),
      null
    );
  });

  it("rates a counter only since it last fell, as a restarted worker's does", () => {
    const history = [
      at(0, [1, units({ bytes: 4000 })]),
      at(1, [1, units({ bytes: 5000 })]),
      at(2, [1, units({ bytes: 1000 })]),
      at(3, [1, units({ bytes: 3000 })]),
    ];
    assert.strictEqual(
      recentRate(history, 1, (s) => s.bytes),
      2000
    );
    assert.strictEqual(
      recentRate(history.slice(0, 3), 1, (s) => s.bytes),
      null
    );
  });
});
