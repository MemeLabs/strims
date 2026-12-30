// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/**
 * Holds playback a target lag behind a live stream's edge, by seeking alone, as the web's src/lib/media/live.ts does.
 *
 * The edge is where media would be had all of it come as promptly as the promptest of the last minute. The target
 * covers how late the stream's media has come, and grows with each stall. Playback starts at the target once the
 * backlog a stream opens with has come, and moves up to it when far behind.
 *
 * It starts with the lateness [last] saw, of the same stream.
 *
 * Times are in milliseconds: arrivals on a clock that only goes forward, media on the player's timeline. Media
 * arrives on one thread, and playback asks on others.
 */
internal class LiveEdge(last: LiveEdge? = null) {
  class Playback(
    val now: Long,
    val position: Long,
    /** The end of the media held. */
    val frontier: Long,
    val paused: Boolean = false,
    val seeking: Boolean = false,
    /** Playback waits for media. */
    val waiting: Boolean = false,
  )

  private class Arrival(val at: Long, val ahead: Long)

  private class Episode(var end: Long, var late: Long)

  /** Arrivals by how far their media was ahead of the clock, decreasing. */
  private val arrivals = ArrayDeque<Arrival>()
  /** Stretches of late arrivals. */
  private val episodes = ArrayDeque<Episode>()
  /** How far ahead the edge was at recent ticks. */
  private val history = ArrayDeque<Arrival>()
  private var firstAt: Long? = null
  private var joined = false
  private var ended = false
  private var target = MIN_TARGET.toDouble()
  private var bump = 0.0
  private var lastTick: Long? = null
  private var stalled = false

  init {
    if (last != null) {
      synchronized(last) {
        last.episodes.mapTo(episodes) { Episode(it.end, it.late) }
        target = last.target
        bump = last.bump
        lastTick = last.lastTick
      }
    }
  }

  @get:Synchronized
  val targetMs
    get() = target.toLong()

  /** The stream ended, and nothing came since. */
  @get:Synchronized
  val over
    get() = ended

  /** Media up to [frontier] can play as of [at]. */
  @Synchronized
  fun arrive(at: Long, frontier: Long) {
    ended = false
    if (firstAt == null) firstAt = at
    expire(at)
    val ahead = frontier - at
    while (arrivals.isNotEmpty() && arrivals.last().ahead <= ahead) arrivals.removeLast()
    arrivals += Arrival(at, ahead)
    val late = arrivals.first().ahead - ahead
    // Later still is an outage, which no lag would cover.
    if (late !in DELIVERY_TARGET + 1..DELIVERY_MAX) return
    val last = episodes.lastOrNull()
    if (last != null && at - last.end <= EPISODE_GAP) {
      last.end = at
      last.late = max(last.late, late)
    } else {
      episodes += Episode(at, late)
      if (episodes.size > MAX_EPISODES) episodes.removeFirst()
    }
  }

  /** The timeline changed: the arrivals so far say nothing of the edge. */
  @Synchronized
  fun relearn() {
    arrivals.clear()
    history.clear()
    firstAt = null
  }

  @Synchronized
  fun end() {
    ended = true
  }

  /** Whether playback starts, or goes on after [rebuffering], with [buffered] of media ahead of it. */
  @Synchronized
  fun starts(buffered: Long, rebuffering: Boolean) =
    joined && (ended || buffered >= (if (rebuffering) targetMs else MIN_AHEAD))

  /** Where playback should move to; null to go on as it is. */
  @Synchronized
  fun tick(p: Playback): Long? {
    expire(p.now)
    updateTarget(p.now)
    val ahead = arrivals.firstOrNull()?.ahead
    if (!joined) return ahead?.let { join(p, it) }
    if (ended) return null
    if (p.paused || (!p.waiting && !p.seeking)) {
      stalled = false
    } else if (p.waiting && !p.seeking && !stalled) {
      stalled = true
      bump += STALL_BUMP
      target = min(MAX_TARGET.toDouble(), target + STALL_BUMP)
    }
    if (p.paused || p.seeking || ahead == null) return null
    val live = min(p.now + ahead, p.frontier) - targetMs
    return live.takeIf { it - p.position > SEEK_EXCESS }
  }

  private fun join(p: Playback, ahead: Long): Long? {
    history += Arrival(p.now, ahead)
    while (history.size > 1 && history[1].at <= p.now - JOIN_SETTLE) history.removeFirst()
    val waited = p.now - (firstAt ?: p.now)
    val first = history.first()
    val settled = first.at <= p.now - JOIN_SETTLE && ahead - first.ahead < JOIN_SETTLE_RISE
    if (waited < JOIN_MAX_WAIT && !ended && (!settled || p.now + ahead < targetMs)) return null
    val live = min(max(p.now + ahead - targetMs, 0), p.frontier - MIN_AHEAD)
    if (live < 0) return null
    joined = true
    return live
  }

  private fun expire(now: Long) {
    while (arrivals.isNotEmpty() && arrivals.first().at < now - EDGE_WINDOW) arrivals.removeFirst()
  }

  /** The lateness still covered: a stream that was so late more often is covered for longer. */
  private fun held(now: Long): Long {
    var end = Long.MIN_VALUE
    episodes.sortedByDescending { it.late }.forEachIndexed { n, episode ->
      end = max(end, episode.end)
      if (now < end + min(MAX_HOLD.toDouble(), EPISODE_HOLD * 2.0.pow(n)).toLong()) return episode.late
    }
    return 0
  }

  private fun updateTarget(now: Long) {
    val elapsed = max(0, now - (lastTick ?: now))
    lastTick = now
    bump *= 0.5.pow(elapsed.toDouble() / STALL_HALF_LIFE)
    val want = min(MAX_TARGET.toDouble(), max(held(now), DELIVERY_TARGET) + bump + MARGIN)
    if (want >= target) target = want
    else if (arrivals.isNotEmpty() && firstAt?.let { it <= now - INFORMED } == true) {
      target = max(want, target - FALL_RATE * elapsed)
    }
  }

  private companion object {
    const val DELIVERY_TARGET = 1_250L
    const val DELIVERY_MAX = 4_250L
    const val MARGIN = 300L
    const val MIN_TARGET = DELIVERY_TARGET + MARGIN
    const val MAX_TARGET = DELIVERY_MAX + MARGIN
    const val EDGE_WINDOW = 60_000L
    const val STALL_BUMP = 250L
    const val STALL_HALF_LIFE = 60_000L
    const val EPISODE_GAP = 60_000L
    const val EPISODE_HOLD = 30 * 60_000L
    const val MAX_HOLD = 4 * 60 * 60_000L
    const val MAX_EPISODES = 256
    const val FALL_RATE = 0.05
    const val INFORMED = 10_000L
    const val SEEK_EXCESS = 2_000L
    const val JOIN_SETTLE = 300L
    const val JOIN_SETTLE_RISE = 100L
    const val JOIN_MAX_WAIT = 3_000L
    const val MIN_AHEAD = 100L
  }
}
