// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import java.io.IOException
import okio.Buffer
import okio.ByteString

/** Splits a byte stream into its varint-length-prefixed frames. */
internal class FrameReader(private val maxBytes: Int) {
  private val input = Buffer()

  fun push(bytes: ByteString, onFrame: (ByteString) -> Unit) {
    input.write(bytes)
    while (true) {
      var length = 0L
      var prefix = 0
      while (true) {
        if (prefix == input.size.toInt()) return
        val b = input[prefix.toLong()].toInt()
        length = length or ((b and 0x7f).toLong() shl (7 * prefix))
        prefix++
        if (b and 0x80 == 0) break
        if (prefix == 5) throw IOException("malformed message length")
      }
      if (length > maxBytes) throw IOException("message too large")
      if (input.size < prefix + length) return
      input.skip(prefix.toLong())
      onFrame(input.readByteString(length))
    }
  }
}

internal fun writeVarint(out: Buffer, value: Int) {
  var v = value
  while (v and 0x7f.inv() != 0) {
    out.writeByte((v and 0x7f) or 0x80)
    v = v ushr 7
  }
  out.writeByte(v)
}
