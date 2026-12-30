// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LiveEdgeTest {
  private val live = LiveEdge()
  private var now = 0L
  private var position = 0L
  private var frontier = 0L
  private val moves = mutableListOf<Long>()

  /**
   * Runs [ms] of ticks of 200 ms, each after media of as much, and plays unless [paused]. Media stops while it's
   * [quiet], and comes at once after.
   */
  private fun run(ms: Long, paused: Boolean = false, quiet: Boolean = false, waiting: Boolean = false) {
    repeat((ms / 200).toInt()) {
      now += 200
      if (!quiet) {
        frontier = now + 4_000
        live.arrive(now, frontier)
      }
      if (moves.isNotEmpty() && !paused && !waiting) position += 200
      live.tick(LiveEdge.Playback(now, position, frontier, paused = paused, waiting = waiting))?.let {
        moves += it
        position = it
      }
    }
  }

  @Test
  fun `playback starts behind the edge once the backlog has come`() {
    live.arrive(0, 1_000)
    assertNull(live.tick(LiveEdge.Playback(0, 0, 1_000)))
    assertFalse(live.starts(1_000, rebuffering = false))
    run(1_000)
    // Its first look is at 200 ms, and it settles in 300.
    assertEquals(listOf(600 + 4_000 - 1_550L), moves)
    assertTrue(live.starts(1_550, rebuffering = false))
    // After a stall it waits to have its whole lag again.
    assertFalse(live.starts(1_000, rebuffering = true))
  }

  @Test
  fun `a stream that sends no backlog starts once its lag has passed`() {
    live.arrive(0, 500)
    var start: Long? = null
    while (start == null && now < 5_000) {
      now += 200
      start = live.tick(LiveEdge.Playback(now, 0, 500))
    }
    assertEquals(1_200L, now)
    assertEquals(150L, start)
  }

  @Test
  fun `it returns to live after a pause, and not for a little lag`() {
    run(2_000)
    position -= 1_500
    run(1_000)
    assertEquals(1, moves.size)
    run(5_000, paused = true)
    assertEquals(1, moves.size)
    run(200)
    assertEquals(2, moves.size)
    assertTrue(frontier - position in 1_500..1_600)
  }

  @Test
  fun `the lag grows with stalls and falls back slowly`() {
    run(2_000)
    assertEquals(1_550, live.targetMs)
    run(400, waiting = true)
    assertTrue(live.targetMs in 1_790..1_800)
    run(1_000)
    assertTrue(live.targetMs > 1_700)
    run(300_000)
    assertTrue(live.targetMs < 1_570)
  }

  @Test
  fun `the lag covers late media, but not an outage`() {
    run(2_000)
    run(2_600, quiet = true)
    live.arrive(now, frontier + 200)
    live.tick(LiveEdge.Playback(now, position, frontier))
    assertTrue("${live.targetMs}", live.targetMs > 2_500)
    val target = live.targetMs
    run(20_000, quiet = true)
    live.arrive(now, frontier + 200)
    live.tick(LiveEdge.Playback(now, position, frontier))
    assertTrue(live.targetMs <= target)
  }

  @Test
  fun `the lag stays through an outage of over a minute`() {
    run(2_000)
    run(400, waiting = true)
    run(200_000, quiet = true)
    val target = live.targetMs
    run(5_000, quiet = true)
    assertEquals(target, live.targetMs)
  }

  @Test
  fun `a stream opened again keeps its lag, and joins anew`() {
    run(2_000)
    run(2_600, quiet = true)
    live.arrive(now, frontier + 200)
    live.tick(LiveEdge.Playback(now, position, frontier))
    live.end()
    val again = LiveEdge(live)
    assertEquals(live.targetMs, again.targetMs)
    assertFalse(again.over)
    assertFalse(again.starts(5_000, rebuffering = false))
    // What it covers holds once it has arrivals of its own.
    for (at in now..now + 60_000 step 200) {
      again.arrive(at, at)
      again.tick(LiveEdge.Playback(at, at - 3_000, at))
    }
    assertTrue("${again.targetMs}", again.targetMs > 2_500)
  }

  @Test
  fun `an ended stream plays out`() {
    run(2_000)
    live.end()
    assertTrue(live.over)
    assertTrue(live.starts(0, rebuffering = true))
    run(5_000, quiet = true, paused = true)
    assertNull(live.tick(LiveEdge.Playback(now, position, frontier)))
    live.arrive(now, frontier + 1_000)
    assertFalse(live.over)
  }
}
