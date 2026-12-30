// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

/**
 * Whether a rendition plays, judged as the web UI's src/lib/media/rendition-trial.ts does: it fails with a second of
 * media held for [FRAME_MS] and no frame drawn, or [MEDIA_MS] without so much media. Only time between ticks counts.
 */
internal class RenditionTrial {
  enum class Failure {
    /** The device can't decode it. */
    Frames,
    /** Too little came, which says nothing of its codec. */
    Media,
  }

  private var last: Long? = null
  private var waiting = 0L
  private var holding = 0L

  /** Looks at the player at [now] with [buffered] of media to play, in milliseconds. */
  fun tick(now: Long, buffered: Long): Failure? {
    val elapsed = (now - (last ?: now)).coerceIn(0, MAX_TICK_MS)
    last = now
    if (buffered < BUFFERED_MS) {
      waiting += elapsed
      return if (waiting >= MEDIA_MS) Failure.Media else null
    }
    holding += elapsed
    return if (holding >= FRAME_MS) Failure.Frames else null
  }

  private companion object {
    const val BUFFERED_MS = 1_000L
    const val FRAME_MS = 5_000L
    const val MEDIA_MS = 10_000L
    const val MAX_TICK_MS = 500L
  }
}
