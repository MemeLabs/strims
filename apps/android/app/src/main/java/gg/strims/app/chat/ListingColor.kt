// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.network.v1.directory.Listing
import gg.strims.ppspp.proto.Message.DirectoryRef
import kotlin.math.roundToInt

/** Hue in degrees, saturation and lightness in percent. */
data class Hsl(val hue: Int, val saturation: Int, val lightness: Int)

private fun fnv1a(input: String): UInt =
  input.fold(2166136261u) { hash, c -> (hash xor c.code.toUInt()) * 16777619u }

/** Numbers from 0 to 1 by their place, that every client draws from a listing's identity. */
private fun Listing?.random(): (n: Int) -> Double {
  val media = this?.media
  val embed = this?.embed
  val seed =
    when {
      media != null ->
        Regex("[?&]xt=([^&]*)").find(media.swarm_uri)?.groupValues?.get(1)?.substringAfterLast(':')
          ?: media.swarm_uri
      embed != null -> "${embed.id}:${embed.service.value}"
      else -> "default"
    }
  return { n -> fnv1a("$n$seed").toDouble() / 0xffffffffL }
}

/** The color each client gives a listing that has none of its own. */
fun Listing?.generatedColor(): Hsl {
  val random = random()
  return Hsl(
    (random(0) * 360).roundToInt(),
    (random(1) * 80 + 20).roundToInt(),
    (random(2) * 50 + 20).roundToInt(),
  )
}

/** Which dots of a 3 by 3 array each client lights for a listing, column by column. */
fun Listing?.generatedDots(): List<Boolean> {
  val random = random()
  var n = 0
  var density = 0.5
  while (true) {
    val dots = List(9) { random(n++) < density }
    if (dots.any { it }) return dots
    density *= 1.1
  }
}

/** The color the listing's owner chose, as 0xRRGGBB. */
val DirectoryRef.chosenColor: Int?
  get() = themeColor.takeIf { it != 0 }
