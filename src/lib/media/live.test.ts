// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";

import {
  Action,
  DELIVERY_TARGET,
  LiveEdge,
  MAX_TARGET,
  MIN_TARGET,
  PlaybackState,
  SEEK_EXCESS,
  STALL_BUMP,
  STALL_HALF_LIFE,
  TARGET_FALL_RATE,
  TARGET_MARGIN,
  quantile,
} from "./live";
import { Range } from "./ranges";

const TICK = 0.2;
const ARRIVAL = 0.05;
/** A simulated video waits with this little buffered ahead, as Chromium does. */
const UNDERFLOW = 0.1;

// A stream whose media at `frontier(t)` arrives at t, every ARRIVAL seconds
// from `from` to `to`, ticked every TICK seconds. The video is `video(t)`'s
// ranges and fields; without a currentTime, a simulated one follows the
// actions, playing at rate 1 once asked to play, and waits where it would
// leave less than UNDERFLOW buffered ahead. Returns the actions.
const run = (
  live: LiveEdge,
  from: number,
  to: number,
  frontier: (t: number) => number | null,
  video: (t: number) => Partial<PlaybackState> & { ranges: Range[] }
): { t: number; action: Action }[] => {
  const actions: { t: number; action: Action }[] = [];
  let nextTick = from;
  let currentTime = 0;
  let playing = false;
  for (let t = from; t <= to + 1e-9; t += ARRIVAL) {
    const f = frontier(t);
    if (f !== null) live.arrive(t, f);
    if (t >= nextTick - 1e-9) {
      nextTick += TICK;
      const v = video(t);
      let waiting = false;
      if (playing) {
        const stop = (v.ranges[v.ranges.length - 1]?.[1] ?? 0) - UNDERFLOW;
        waiting = currentTime + TICK > stop + 1e-9;
        currentTime = Math.max(currentTime, Math.min(stop, currentTime + TICK));
      }
      const state: PlaybackState = {
        now: t,
        currentTime,
        paused: false,
        seeking: false,
        waiting: v.currentTime === undefined && waiting,
        ...v,
      };
      const action = live.tick(state);
      actions.push({ t, action });
      if (action.seek !== undefined) currentTime = action.seek;
      if (action.play) playing = true;
    }
  }
  return actions;
};

const seeks = (actions: { t: number; action: Action }[]) =>
  actions.filter(({ action }) => action.seek !== undefined);

// Joins a live stream whose media at 100 + t arrives at t, buffered from
// 95, playing at `lag` behind the edge once joined.
const joined = (lag: number) => {
  const live = new LiveEdge();
  const actions = run(
    live,
    0,
    5,
    (t) => 100 + t,
    (t) => ({ ranges: [[95, 100 + t]], ...(live.stats().joined && { currentTime: 100 + t - lag }) })
  );
  assert.strictEqual(seeks(actions).length, 1);
  return live;
};

describe("LiveEdge", () => {
  it("joins once the backlog has arrived, at the target behind the edge", () => {
    const live = new LiveEdge();
    // A 4 s GOP's backlog arrives over 0.5 s, then the stream goes on live.
    const frontier = (t: number) => (t < 0.5 ? 100 + 8 * t : 104 + (t - 0.5));
    const actions = run(live, 0, 3, frontier, (t) => ({ ranges: [[100, frontier(t)]] }));
    const [join] = seeks(actions);
    assert.ok(join.t >= 0.5 + 0.3 - 1e-9, `joined at ${join.t}, before the backlog settled`);
    assert.ok(join.action.play);
    const edge = frontier(join.t);
    assert.ok(Math.abs(join.action.seek - (edge - MIN_TARGET)) < 0.06, `${join.action.seek}`);
  });

  it("joins a stream without a backlog once the target lag of media is buffered", () => {
    const live = new LiveEdge();
    const actions = run(
      live,
      0,
      3,
      (t) => 100 + t,
      (t) => ({ ranges: [[100, 100 + t]] })
    );
    const [join] = seeks(actions);
    assert.ok(join.t >= MIN_TARGET - 1e-9, `joined at ${join.t}`);
    assert.ok(join.action.seek >= 100);
  });

  it("plays through a pause in arrivals as long as the delivery target", () => {
    const live = new LiveEdge();
    const paused = (t: number) => t >= 10 && t < 10 + DELIVERY_TARGET;
    run(
      live,
      0,
      20,
      (t) => (paused(t) ? null : 100 + t),
      (t) => ({ ranges: [[100, 100 + (paused(t) ? 10 : t)]] })
    );
    assert.ok(live.stats().joined);
    assert.strictEqual(live.stats().stalls, 0);
  });

  it("ends a stall by seeking to its position once the target lag of media is buffered", () => {
    const live = joined(MIN_TARGET);
    // Arrivals stop at 105 for 2 s, and the video stalls short of it. Then
    // the backlog comes at twice real time.
    const c = 105 - UNDERFLOW;
    const end = (t: number) => (t < 7 ? 105 : Math.min(100 + t, 105 + 2 * (t - 7)));
    // After the seek: a tick seeking, two waiting, then playing.
    const targets: number[] = [];
    let seekedAt: number | null = null;
    const actions = run(
      live,
      5,
      9.6,
      (t) => (t < 7 ? null : end(t)),
      (t) => {
        targets.push(live.stats().target);
        if (live.stats().stallSeeks > 0) seekedAt ??= t;
        const since = seekedAt === null ? -1 : Math.round((t - seekedAt) / TICK);
        const playing = since >= 3;
        return {
          ranges: [[95, end(t)]],
          currentTime: playing ? c + (since - 3) * TICK : c,
          seeking: since === 0,
          waiting: !playing && since !== 0,
        };
      }
    );
    targets.push(live.stats().target);
    // targets[i + 1] is the target as tick i left it.
    assert.deepStrictEqual(
      seeks(actions).map(({ action }) => action.seek),
      [c]
    );
    const i = actions.findIndex(({ action }) => action.seek !== undefined);
    assert.ok(end(actions[i].t) - c >= targets[i + 1], `${end(actions[i].t) - c} buffered`);
    assert.ok(end(actions[i - 1].t) - c < targets[i], "seeked short of the target");
    const { stalls, stallSeeks, stallTime } = live.stats();
    assert.strictEqual(stalls, 1);
    assert.strictEqual(stallSeeks, 1);
    assert.ok(Math.abs(stallTime - (seekedAt + 3 * TICK - 5)) < 1e-6, `stalled ${stallTime} s`);
  });

  it("seeks to the target once the lag passes it by SEEK_EXCESS", () => {
    const live = joined(MIN_TARGET);
    const actions = run(
      live,
      5,
      5,
      (t) => 100 + t,
      (t) => ({ ranges: [[100, 100 + t]], currentTime: 100 + t - MIN_TARGET - SEEK_EXCESS - 1 })
    );
    const [seek] = seeks(actions);
    assert.ok(Math.abs(seek.action.seek - (100 + seek.t - MIN_TARGET)) < 0.06);
    assert.strictEqual(live.stats().seeks, 1);
  });

  it("sheds lag only down to the target lag of media buffered", () => {
    const live = joined(MIN_TARGET);
    // Arrivals come 1 s late, and 5 s of media is buffered ahead.
    const actions = run(
      live,
      5,
      5,
      (t) => 99 + t,
      (t) => ({ ranges: [[90, 99 + t]], currentTime: 94 + t })
    );
    const [seek] = seeks(actions);
    assert.ok(
      Math.abs(seek.action.seek - (99 + seek.t - MIN_TARGET)) < 1e-6,
      `${seek.action.seek}`
    );
  });

  it("seeks nothing toward the target while arrivals come too late to buffer its lag of media", () => {
    const live = joined(MIN_TARGET);
    // Arrivals come 8 s late at real time, and the video plays 0.2 s behind them.
    const actions = run(
      live,
      5,
      10,
      (t) => 92 + t,
      (t) => ({ ranges: [[90, 92 + t]], currentTime: 91.8 + t })
    );
    assert.ok(live.stats().lag > MIN_TARGET + SEEK_EXCESS, `lag ${live.stats().lag}`);
    assert.strictEqual(seeks(actions).length, 0);
  });

  it("seeks once per stall", () => {
    const live = joined(MIN_TARGET);
    // Stalled 6 s behind the edge with all of it buffered but the last
    // 0.2 s, and still waiting where the seek lands as media comes.
    const state = (now: number, currentTime: number): PlaybackState => ({
      now,
      currentTime,
      ranges: [[90, now + 99.8]],
      paused: false,
      seeking: false,
      waiting: true,
    });
    const { seek } = live.tick(state(5.2, 99));
    assert.ok(seek - 99 > SEEK_EXCESS, `${seek}`);
    assert.deepStrictEqual(live.tick({ ...state(5.4, seek), seeking: true }), {});
    assert.deepStrictEqual(live.tick(state(5.6, seek)), {});
    assert.deepStrictEqual(live.tick(state(5.8, seek)), {});
    const { stalls, seeks: skips, stallSeeks } = live.stats();
    assert.deepStrictEqual({ stalls, skips, stallSeeks }, { stalls: 1, skips: 1, stallSeeks: 0 });
  });

  it("jumps a position at a range's end to the next range", () => {
    const live = joined(MIN_TARGET);
    const actions = run(
      live,
      5,
      5,
      (t) => 100 + t,
      () => ({
        ranges: [
          [100, 103],
          [103.04, 105],
        ],
        currentTime: 102.98,
      })
    );
    assert.strictEqual(seeks(actions)[0].action.seek, 103.04);
    assert.strictEqual(live.stats().holeJumps, 1);
  });

  it("jumps a stalled position short of a hole to the next range", () => {
    const live = joined(MIN_TARGET);
    const actions = run(
      live,
      5,
      5,
      (t) => 100 + t,
      () => ({
        ranges: [
          [100, 103],
          [103.08, 105],
        ],
        currentTime: 102.89,
        waiting: true,
      })
    );
    assert.strictEqual(seeks(actions)[0].action.seek, 103.08);
  });

  it("leaves a playing position short of a hole to play on", () => {
    const live = joined(MIN_TARGET);
    const actions = run(
      live,
      5,
      5,
      (t) => 100 + t,
      () => ({
        ranges: [
          [100, 103],
          [103.08, 105],
        ],
        currentTime: 102.7,
      })
    );
    assert.strictEqual(seeks(actions).length, 0);
  });

  it("raises the target to the arrivals' lateness quantile plus its margin, up to the delivery SLO's maximum", () => {
    const live = new LiveEdge();
    // Every other arrival comes 4 s late.
    run(
      live,
      0,
      20,
      (t) => 100 + t - (Math.round(t / ARRIVAL) % 2 ? 4 : 0),
      (t) => ({ ranges: [[100, 100 + t]], currentTime: 100 + t - 4.5 })
    );
    assert.ok(Math.abs(live.stats().target - (4 + TARGET_MARGIN)) < 0.01, `${live.stats().target}`);
  });

  it("leaves outages out of the target", () => {
    const live = new LiveEdge();
    // The stream stops for 10 s, then its backlog comes at once.
    const frontier = (t: number) => (t < 5 ? 100 + t : t < 15 ? null : 100 + t);
    run(live, 0, 16, frontier, (t) => ({ ranges: [[100, 100 + Math.min(t, 5)]] }));
    live.arrive(15.01, 105.5);
    run(
      live,
      15.05,
      16,
      (t) => 100 + t,
      (t) => ({ ranges: [[100, 100 + t]] })
    );
    assert.strictEqual(live.stats().jitter, 0);
    assert.ok(live.stats().outages > 0);
  });

  it("holds the target at the least while arrivals are prompt", () => {
    const live = new LiveEdge();
    run(
      live,
      0,
      40,
      (t) => 100 + t,
      (t) => ({ ranges: [[100, 100 + t]], currentTime: 100 + t - MIN_TARGET })
    );
    assert.strictEqual(live.stats().target, MIN_TARGET);
  });

  it("lowers the target slowly once late arrivals leave its window", () => {
    const live = new LiveEdge();
    // Every other arrival comes 2 s late for 10 s, then all come promptly.
    const frontier = (t: number) => 100 + t - (t < 10 && Math.round(t / ARRIVAL) % 2 ? 2 : 0);
    const video = (t: number) => ({
      ranges: [[100, 100 + t]] as Range[],
      currentTime: 100 + t - 2.5,
    });
    run(live, 0, 10, frontier, video);
    const high = live.stats().target;
    assert.ok(Math.abs(high - (2 + TARGET_MARGIN)) < 0.01, `${high}`);
    // Under 2% of the window's arrivals are late from about 39 s on.
    run(live, 10.05, 45, frontier, video);
    const falling = live.stats().target;
    assert.ok(falling < high && falling > MIN_TARGET, `${falling}`);
    run(live, 45.05, 50, frontier, video);
    const fell = falling - live.stats().target;
    assert.ok(Math.abs(fell - 5 * TARGET_FALL_RATE) < 0.02, `fell ${fell} in 5 s`);
    run(live, 50.05, 80, frontier, video);
    assert.strictEqual(live.stats().target, MIN_TARGET);
  });

  it("bumps the target for a stall", () => {
    const live = joined(MIN_TARGET);
    const before = live.stats().target;
    run(
      live,
      5,
      5.4,
      (t) => 100 + t,
      (t) => ({ ranges: [[100, 100 + t]], currentTime: 100 + t - before, waiting: true })
    );
    assert.strictEqual(live.stats().stalls, 1);
    assert.ok(live.stats().target >= before + STALL_BUMP - 0.01);
  });

  it("keeps a stall's bump above the least target as it halves", () => {
    const live = joined(MIN_TARGET);
    run(
      live,
      5,
      15,
      (t) => 100 + t,
      (t) => ({ ranges: [[95, 100 + t]], currentTime: 100 + t - MIN_TARGET, waiting: t < 5.1 })
    );
    assert.strictEqual(live.stats().stalls, 1);
    const bump = STALL_BUMP * Math.pow(0.5, 10 / STALL_HALF_LIFE);
    assert.ok(Math.abs(live.stats().target - (MIN_TARGET + bump)) < 0.01, `${live.stats().target}`);
  });

  it("caps the target", () => {
    const live = joined(MIN_TARGET);
    // A stall every other tick.
    run(
      live,
      5,
      13,
      (t) => 100 + t,
      (t) => ({
        ranges: [[95, 100 + t]],
        currentTime: 100 + t - MIN_TARGET,
        waiting: Math.round(t / TICK) % 2 === 0,
      })
    );
    assert.ok(live.stats().stalls > (MAX_TARGET - MIN_TARGET) / STALL_BUMP);
    assert.strictEqual(live.stats().target, MAX_TARGET);
  });

  it("seeks nothing behind the edge after relearning, until arrivals come", () => {
    const live = joined(MIN_TARGET);
    live.relearn();
    const actions = run(
      live,
      5,
      5.4,
      () => null,
      () => ({ ranges: [[100, 105]], currentTime: 100.5 })
    );
    assert.strictEqual(seeks(actions).length, 0);
  });

  it("joins again after rejoining", () => {
    const live = joined(MIN_TARGET);
    live.rejoin();
    const actions = run(
      live,
      5,
      8,
      (t) => 100 + t,
      (t) => ({ ranges: [[105, 100 + t]] })
    );
    assert.strictEqual(seeks(actions).length, 1);
    assert.ok(seeks(actions)[0].action.play);
  });
});

describe("quantile", () => {
  it("takes the value at the quantile's rank", () => {
    assert.strictEqual(quantile([5, 1, 4, 2, 3], 0.5), 3);
    assert.strictEqual(quantile([5, 1, 4, 2, 3], 0.98), 5);
    assert.strictEqual(quantile([], 0.5), 0);
  });
});
