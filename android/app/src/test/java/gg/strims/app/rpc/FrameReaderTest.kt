// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import java.io.IOException
import okio.Buffer
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class FrameReaderTest {
  private val frames = listOf(0, 1, 127, 128, 20_000).map { n -> ByteArray(n) { it.toByte() }.toByteString() }
  private val wire = Buffer().also { b -> frames.forEach { writeVarint(b, it.size); b.write(it) } }.readByteString()

  @Test
  fun framesSurviveAnySplit() {
    for (step in listOf(1, 7, 129, wire.size)) {
      val got = mutableListOf<ByteString>()
      val reader = FrameReader(20_000)
      for (i in 0 until wire.size step step) {
        reader.push(wire.substring(i, minOf(i + step, wire.size)), got::add)
      }
      assertEquals(frames, got)
    }
  }

  @Test
  fun oversizedFramesAreRefused() {
    assertThrows(IOException::class.java) { FrameReader(19_999).push(wire) {} }
  }
}
