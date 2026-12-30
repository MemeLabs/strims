// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import android.content.Context
import android.graphics.Paint
import gg.strims.app.R

/** The skin tones a chat setting may hold, lightest first; none is "". */
val SKIN_TONES = listOf("\uD83C\uDFFB", "\uD83C\uDFFC", "\uD83C\uDFFD", "\uD83C\uDFFE", "\uD83C\uDFFF")

/** An emoji, and by skin tone the forms of it that can be drawn. */
class Emoji(val text: String, private val toned: Map<String, String>, val label: String, val tags: List<String>) {
  fun withTone(tone: String): String = toned[tone] ?: text

  fun matches(query: String): Boolean = label.contains(query, true) || tags.any { it.contains(query, true) }
}

class EmojiGroup(val key: String, val name: String, val emoji: List<Emoji>)

/** Reads res/raw/emoji.txt, which hack/android/emoji.py describes, without the emoji not [drawable]. */
fun parseEmoji(lines: Sequence<String>, drawable: (String) -> Boolean): List<EmojiGroup> {
  val groups = mutableListOf<Pair<List<String>, MutableList<Emoji>>>()
  for (line in lines.drop(1)) {
    val fields = line.split('\t')
    if (line.startsWith("=")) {
      groups += fields to mutableListOf()
    } else if (drawable(fields[0])) {
      val (text, light, label) = fields
      val toned =
        if (light.isEmpty()) emptyMap()
        else SKIN_TONES.associateWith { light.replace(SKIN_TONES[0], it) }.filterValues(drawable)
      groups.last().second += Emoji(text, toned, label, fields.drop(3))
    }
  }
  return groups.map { (header, emoji) -> EmojiGroup(header[0].drop(1), header[1], emoji) }
}

/** The emoji the device's font has, named in the app's language. */
object EmojiSet {
  @Volatile private var loaded: Pair<String, List<EmojiGroup>>? = null

  private fun language(context: Context) = context.resources.configuration.locales.toLanguageTags()

  fun get(context: Context): List<EmojiGroup>? = loaded?.takeIf { it.first == language(context) }?.second

  /** Takes long enough to be kept off the main thread. */
  fun load(context: Context): List<EmojiGroup> =
    get(context)
      ?: context.resources.openRawResource(R.raw.emoji).bufferedReader().useLines { lines ->
        val paint = Paint()
        parseEmoji(lines, paint::hasGlyph).also { loaded = language(context) to it }
      }
}
