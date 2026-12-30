// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import android.content.SharedPreferences
import androidx.core.content.edit

/**
 * The HEVC and AV1 codecs that failed to play on this device, skipped for 30 days. H.264 is what every viewer plays.
 * Another [build] of the system starts with none.
 */
internal class CodecFailures(
  private val prefs: SharedPreferences,
  private val build: String,
  private val now: () -> Long = System::currentTimeMillis,
) {
  /** When each failed. */
  private var failures: Map<String, Long> =
    if (prefs.getString(BUILD, null) != build) emptyMap()
    else
      prefs.getStringSet(FAILURES, null).orEmpty().associate {
        it.substringBefore('|') to (it.substringAfter('|').toLongOrNull() ?: 0)
      }

  fun has(codec: String) = failures[codec]?.let { now() - it < TTL_MS } == true

  fun record(codec: String) {
    if (codecFamily(codec) !in listOf(CodecFamily.Hevc, CodecFamily.Av1)) return
    failures =
      (failures + (codec to now()))
        .filterKeys(::has)
        .plus(codec to now())
        .entries
        .sortedByDescending { it.value }
        .take(MAX_FAILURES)
        .associate { it.key to it.value }
    prefs.edit {
      putString(BUILD, build)
      putStringSet(FAILURES, failures.map { "${it.key}|${it.value}" }.toSet())
    }
  }

  private companion object {
    const val BUILD = "codecFailuresBuild"
    const val FAILURES = "codecFailures"
    const val MAX_FAILURES = 32
    const val TTL_MS = 30L * 24 * 60 * 60 * 1000
  }
}
