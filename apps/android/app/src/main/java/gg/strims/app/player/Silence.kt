// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import kotlin.math.roundToLong

/** A silent frame and the samples it lasts. */
internal data class SilentFrame(val data: ByteArray, val samples: Int)

/** An audio codec's silent [frames], longest first, each lasting a whole number of the last's. */
internal class Silence(private val frames: List<SilentFrame>, private val sampleRate: Int) {
  val stepUs = us(frames.last().samples)

  fun us(samples: Int) = samples * 1_000_000L / sampleRate

  /** The frames that last [durationUs], to the nearest of the shortest. */
  fun cover(durationUs: Long): List<SilentFrame> {
    val step = frames.last().samples
    var steps = (durationUs.toDouble() * sampleRate / 1_000_000 / step).roundToLong()
    return frames
      .flatMap { frame ->
        val each = frame.samples / step
        val count = (steps / each).toInt()
        steps %= each
        List(count) { frame }
      }
      .asReversed()
  }
}

/** The channel elements of each AAC channel configuration: Single, Channel pair, LFE. */
private val aacLayouts = listOf("S", "C", "SC", "SCS", "SCC", "SCCL", "SCCCL")

/** AAC-LC's frame of no spectrum; null for channels its config's number doesn't lay out. */
internal fun aacSilence(channelConfig: Int, frameSamples: Int, sampleRate: Int): Silence? {
  val layout = aacLayouts.getOrNull(channelConfig - 1) ?: return null
  val bits = StringBuilder()
  fun put(value: Int, count: Int) {
    bits.append(value.toString(2).padStart(count, '0'))
  }
  // The gain, then a long window of no bands, and no pulse, noise shaping or gain control.
  fun channel() {
    put(100, 8)
    put(0, 14)
  }
  val tags = HashMap<Char, Int>()
  for (element in layout) {
    put(mapOf('S' to 0, 'C' to 1, 'L' to 3).getValue(element), 3)
    val tag = tags.getOrDefault(element, 0)
    tags[element] = tag + 1
    put(tag, 4)
    if (element == 'C') {
      put(0, 1)
      channel()
    }
    channel()
  }
  put(7, 3)
  val data = bits.chunked(8) { it.toString().padEnd(8, '0').toInt(2).toByte() }.toByteArray()
  return Silence(listOf(SilentFrame(data, frameSamples)), sampleRate)
}

/** CELT's silent frames of 20, 10, 5 and 2.5 ms, one packet for each of [streams], the first [coupled] in stereo. */
internal fun opusSilence(streams: Int, coupled: Int): Silence? {
  if (streams == 0) return null
  val frames =
    listOf(31 to 960, 30 to 480, 29 to 240, 28 to 120).map { (config, samples) ->
      val packets =
        (0..<streams).flatMap { s ->
          val toc = config shl 3 or (if (s < coupled) 4 else 0)
          // All but the last packet say their length.
          if (s < streams - 1) listOf(toc, 2, 0xff, 0xfe) else listOf(toc, 0xff, 0xfe)
        }
      SilentFrame(ByteArray(packets.size) { packets[it].toByte() }, samples)
    }
  return Silence(frames, 48_000)
}
