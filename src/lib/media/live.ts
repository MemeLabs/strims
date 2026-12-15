// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Range } from "./ranges";

// Times are seconds: arrival times on the window's clock, media times on
// the SourceBuffer's timeline.

/**
 * The swarm's delivery SLO, hack/simlab/verdict.py's DELIVERY_TARGET_MS and
 * DELIVERY_MAX_MS: how late media may come behind the live edge.
 */
export const DELIVERY_TARGET = 1.25;
export const DELIVERY_MAX = 4.25;
/**
 * Lag added to the arrival jitter the target covers: appending, decoding,
 * the remuxer holding each track's last unit, and the media an engine
 * still holds when it stops for more (Chromium waits with about 0.1 s
 * buffered).
 */
export const TARGET_MARGIN = 0.3;
/** The least and most target lag: the delivery SLO's target and maximum covered. */
export const MIN_TARGET = DELIVERY_TARGET + TARGET_MARGIN;
export const MAX_TARGET = DELIVERY_MAX + TARGET_MARGIN;
/** Seconds of arrivals the live edge is estimated from. */
export const EDGE_WINDOW = 60;
/**
 * Arrivals later than this behind the live edge are outages, such as a
 * swarm reader blocked at a missing chunk: the target doesn't cover them.
 */
export const OUTAGE_LATENESS = DELIVERY_MAX;
/**
 * Added to the target per stall, and to the lag the target covers, where
 * it halves every STALL_HALF_LIFE seconds.
 */
export const STALL_BUMP = 0.25;
export const STALL_HALF_LIFE = 60;
/**
 * Arrivals later than DELIVERY_TARGET, each within EPISODE_GAP seconds of
 * the last, are a late episode, as late as the latest of them.
 */
export const EPISODE_GAP = 60;
/**
 * A lateness n of the session's late episodes reached stays covered
 * EPISODE_HOLD * 2^(n - 1) seconds past the last of them, at most MAX_HOLD.
 */
export const EPISODE_HOLD = 30 * 60;
export const MAX_HOLD = 4 * 60 * 60;
/** The late episodes kept: the latest. */
export const MAX_EPISODES = 256;
/** The most the target falls per second, once JITTER_INFORMED seconds of arrivals came. */
export const TARGET_FALL_RATE = 0.05;
export const JITTER_INFORMED = 10;
/**
 * The least lag a seek toward the target sheds: a seek costs a decode from
 * the keyframe before.
 */
export const SEEK_EXCESS = 2;
/**
 * A join waits while the live edge rose more than JOIN_SETTLE_RISE in the
 * last JOIN_SETTLE seconds beyond real time: the reader's backlog, its
 * GOP from the keyframe, is still arriving.
 */
export const JOIN_SETTLE = 0.3;
export const JOIN_SETTLE_RISE = 0.1;
/** The longest a join waits for the backlog and for target lag of media. */
export const JOIN_MAX_WAIT = 3;
/** Media a seek leaves ahead of the playback position. */
export const MIN_AHEAD = 0.1;
/**
 * A playback position this close to its range's end, or stalled anywhere,
 * with a later range, jumps to it.
 */
export const RANGE_END_EPSILON = 0.15;

/** What the video shows at a tick. */
export interface PlaybackState {
  /** The window's clock. */
  now: number;
  currentTime: number;
  /** The buffered ranges, normalized. */
  ranges: Range[];
  paused: boolean;
  seeking: boolean;
  /** The video waits for media. */
  waiting: boolean;
}

/** What a tick asks of the video. */
export interface Action {
  seek?: number;
  /** Start playing: the join's seek is set. */
  play?: boolean;
}

export interface LiveStats {
  joined: boolean;
  /** Seconds from the first arrival to the join's seek. */
  joinTime: number | null;
  /** Seconds behind the estimated live edge. */
  lag: number | null;
  target: number;
  /** The arrival lateness the target covers: the late episodes held, 0 without any. */
  jitter: number;
  stalls: number;
  stallTime: number;
  /** Seeks to a stalled position, which ended its stall. */
  stallSeeks: number;
  seeks: number;
  holeJumps: number;
  /** Arrivals that came as outages. */
  outages: number;
}

/**
 * Holds a live stream's playback at a target lag behind its live edge, at
 * playback rate 1.
 *
 * The live edge is where media would be at the latest had it come as
 * promptly as the most prompt arrival of the last EDGE_WINDOW seconds: the
 * clock plus the most media time ahead of arrival time any arrival had. An
 * arrival's lateness is how far it fell behind that edge. The target lag
 * covers the lateness of the late episodes it holds (EPISODE_HOLD), at
 * least DELIVERY_TARGET, plus a bump per stall and TARGET_MARGIN, up to
 * MAX_TARGET; it rises at once and falls slowly.
 *
 * A join waits for the backlog its reader rewound to, then seeks to the
 * target lag behind the edge within the newest buffered range. A stall
 * ends with a seek to its own position once the target lag of media is
 * buffered past it, unless a seek already came in it. Playback seeks
 * toward the target once that sheds more than SEEK_EXCESS of lag and
 * leaves the target lag of media buffered. A playback position in a hole,
 * or at a range's end with a later range, jumps to the next range.
 */
export class LiveEdge {
  /** Arrivals, kept for their media time ahead of arrival time, `ahead`, decreasing. */
  private edge: { at: number; ahead: number }[] = [];
  /** Late episodes, by their last arrival, `end`, and as late as they came, `late`. */
  private episodes: { end: number; late: number }[] = [];
  /** `ahead` of the edge, at recent ticks, for the join's settling. */
  private history: { now: number; ahead: number }[] = [];
  private firstAt: number | null = null;
  private joined = false;
  private target = MIN_TARGET;
  private jitter = 0;
  private bump = 0;
  private lastTick: number | null = null;
  private stallStart: number | null = null;
  /** A seek came since the open stall began. */
  private stallSeeked = false;
  private counts = {
    stalls: 0,
    stallTime: 0,
    stallSeeks: 0,
    seeks: 0,
    holeJumps: 0,
    outages: 0,
  };
  private joinTime: number | null = null;
  private lag: number | null = null;

  // Media up to `frontier` became playable at `at`.
  arrive(at: number, frontier: number): void {
    this.firstAt ??= at;
    this.expire(at);
    const ahead = frontier - at;
    while (this.edge.length && this.edge[this.edge.length - 1].ahead <= ahead) {
      this.edge.pop();
    }
    this.edge.push({ at, ahead });
    const late = this.edge[0].ahead - ahead;
    if (late > OUTAGE_LATENESS) {
      this.counts.outages++;
    } else if (late > DELIVERY_TARGET) {
      const last = this.episodes[this.episodes.length - 1];
      if (last && at - last.end <= EPISODE_GAP) {
        last.end = at;
        last.late = Math.max(last.late, late);
      } else {
        this.episodes.push({ end: at, late });
        if (this.episodes.length > MAX_EPISODES) this.episodes.shift();
      }
    }
  }

  /**
   * The timeline changed: the arrivals so far say nothing of the edge. The
   * late episodes stay.
   */
  relearn(): void {
    this.edge = [];
    this.history = [];
    this.firstAt = null;
  }

  /** The video lost its media, such as for a new MediaSource: join again. */
  rejoin(): void {
    this.relearn();
    this.joined = false;
    this.stallStart = null;
  }

  tick(s: PlaybackState): Action {
    this.expire(s.now);
    this.updateTarget(s.now);
    const edge = this.edge.length ? s.now + this.edge[0].ahead : null;
    this.lag = edge === null || !this.joined ? null : edge - s.currentTime;
    if (edge !== null) {
      this.history.push({ now: s.now, ahead: this.edge[0].ahead });
      while (this.history.length > 1 && this.history[1].now <= s.now - JOIN_SETTLE) {
        this.history.shift();
      }
    }
    if (!this.joined) {
      return this.join(s, edge);
    }

    // A stall lasts until the video plays again: a seek holds it open.
    if (s.paused || (!s.waiting && !s.seeking)) {
      if (this.stallStart !== null) {
        this.counts.stallTime += s.now - this.stallStart;
        this.stallStart = null;
      }
    } else if (s.waiting && !s.seeking && this.stallStart === null) {
      this.stallStart = s.now;
      this.stallSeeked = false;
      this.counts.stalls++;
      this.bump += STALL_BUMP;
      this.target = Math.min(MAX_TARGET, this.target + STALL_BUMP);
    }
    if (s.paused || s.seeking) {
      return {};
    }

    // Browsers stall short of a hole and don't cross it. The remuxer fills
    // audio holes with silence; those it leaves are over 3 s or of a codec
    // without silent frames, and a browser drops video from one up to the
    // next keyframe.
    const t = s.currentTime;
    const inRange = s.ranges.some(([a, b]) => t >= a && t < b - RANGE_END_EPSILON);
    const next = s.ranges.find(([a]) => a > t);
    if (next && (!inRange || s.waiting)) {
      this.counts.holeJumps++;
      return this.seek(next[0]);
    }

    const p = edge === null ? null : this.position(edge, s.ranges);
    if (p !== null && p - t > SEEK_EXCESS) {
      this.counts.seeks++;
      return this.seek(p);
    }

    // Chromium waits for more media after each underflow, doubling what it
    // waits for up to 3 s, until a seek.
    if (this.stallStart !== null && !this.stallSeeked) {
      const range = s.ranges.find(([a, b]) => t >= a && t <= b);
      if (range && range[1] - t >= this.target) {
        this.counts.stallSeeks++;
        return this.seek(t);
      }
    }
    return {};
  }

  private seek(p: number): Action {
    this.stallSeeked = true;
    return { seek: p };
  }

  stats(): LiveStats {
    return {
      joined: this.joined,
      joinTime: this.joinTime,
      lag: this.lag,
      target: this.target,
      jitter: this.jitter,
      ...this.counts,
    };
  }

  private join(s: PlaybackState, edge: number | null): Action {
    const last = s.ranges[s.ranges.length - 1];
    if (edge === null || !last) {
      return {};
    }
    const waited = s.now - this.firstAt;
    const first = this.history[0];
    const settled =
      first !== undefined &&
      first.now <= s.now - JOIN_SETTLE &&
      this.edge[0].ahead - first.ahead < JOIN_SETTLE_RISE;
    if (!settled && waited < JOIN_MAX_WAIT) {
      return {};
    }
    let p = edge - this.target;
    if (p < last[0]) {
      if (waited < JOIN_MAX_WAIT) {
        return {};
      }
      p = last[0];
    }
    p = Math.min(p, last[1] - MIN_AHEAD);
    if (p < last[0]) {
      return {};
    }
    this.joined = true;
    this.joinTime = waited;
    return { seek: p, play: true };
  }

  // The target lag behind `edge` in the newest range, at most its end less
  // the target lag of media; null without room.
  private position(edge: number, ranges: Range[]): number | null {
    const last = ranges[ranges.length - 1];
    if (!last) return null;
    const p = Math.min(edge - this.target, last[1] - this.target);
    return p >= last[0] ? p : null;
  }

  private expire(now: number): void {
    while (this.edge.length && this.edge[0].at < now - EDGE_WINDOW) {
      this.edge.shift();
    }
  }

  // The most lateness the late episodes hold at `now`, 0 without any.
  private held(now: number): number {
    const byLate = [...this.episodes].sort((a, b) => b.late - a.late);
    let end = -Infinity;
    for (let n = 1; n <= byLate.length; n++) {
      const e = byLate[n - 1];
      end = Math.max(end, e.end);
      if (now < end + Math.min(MAX_HOLD, EPISODE_HOLD * 2 ** (n - 1))) {
        return e.late;
      }
    }
    return 0;
  }

  private updateTarget(now: number): void {
    const dt = this.lastTick === null ? 0 : Math.max(0, now - this.lastTick);
    this.lastTick = now;
    this.bump *= Math.pow(0.5, dt / STALL_HALF_LIFE);
    this.jitter = this.held(now);
    const want = Math.min(
      MAX_TARGET,
      Math.max(this.jitter, DELIVERY_TARGET) + this.bump + TARGET_MARGIN
    );
    const informed =
      this.edge.length > 0 && this.firstAt !== null && this.firstAt <= now - JITTER_INFORMED;
    if (want >= this.target) {
      this.target = want;
    } else if (informed) {
      this.target = Math.max(want, this.target - TARGET_FALL_RATE * dt);
    }
  }
}
