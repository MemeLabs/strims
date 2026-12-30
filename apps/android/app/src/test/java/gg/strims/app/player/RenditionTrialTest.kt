// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import android.media.MediaCodec
import androidx.media3.common.PlaybackException
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

private const val DAY_MS = 24 * 60 * 60 * 1000L

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class RenditionTrialTest {
  /** How long a trial with [buffered] takes to fail, and how. */
  private fun failure(buffered: Long): Pair<Long, RenditionTrial.Failure> {
    val trial = RenditionTrial()
    var now = 0L
    while (true) {
      trial.tick(now, buffered)?.let { return now to it }
      now += 200
    }
  }

  @Test
  fun `a rendition fails that draws nothing or sends nothing`() {
    assertEquals(5_000L to RenditionTrial.Failure.Frames, failure(1_000))
    assertEquals(10_000L to RenditionTrial.Failure.Media, failure(900))
  }

  @Test
  fun `failed codecs are kept for 30 days, by the build that failed them`() {
    val context = ApplicationProvider.getApplicationContext<Context>()
    val prefs = context.getSharedPreferences("test", Context.MODE_PRIVATE)
    var now = 0L
    fun failures(build: String = "a") = CodecFailures(prefs, build) { now }
    failures().record("hvc1.1.6.L123.B0")
    failures().record("avc1.640028")
    assertTrue(failures().has("hvc1.1.6.L123.B0"))
    assertFalse(failures().has("hvc1.2.4.L123.B0"))
    assertFalse("every viewer plays H.264", failures().has("avc1.640028"))
    assertFalse(failures("b").has("hvc1.1.6.L123.B0"))
    now = 29 * DAY_MS
    assertTrue(failures().has("hvc1.1.6.L123.B0"))
    now = 30 * DAY_MS
    assertFalse(failures().has("hvc1.1.6.L123.B0"))
  }

  @Test
  fun `a decoder there is no room for says nothing of its codec`() {
    fun failure(code: Int, action: Int = 0): PlaybackException {
      val make = MediaCodec.CodecException::class.java.getDeclaredConstructor(Int::class.java, Int::class.java, String::class.java)
      make.isAccessible = true
      val cause = IllegalStateException(make.newInstance(code, action, "") as Throwable)
      return PlaybackException("", cause, PlaybackException.ERROR_CODE_DECODER_INIT_FAILED)
    }
    assertTrue(decoderWanting(failure(MediaCodec.CodecException.ERROR_INSUFFICIENT_RESOURCE)))
    // Transient, as the platform numbers it.
    assertTrue(decoderWanting(failure(-1, action = 1)))
    assertFalse(decoderWanting(failure(-1)))
  }
}
