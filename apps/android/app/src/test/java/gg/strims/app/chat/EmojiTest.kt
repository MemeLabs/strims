// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EmojiTest {
  private val light = SKIN_TONES.first()
  private val dark = SKIN_TONES.last()

  @Test
  fun `an emoji the device can't draw is left out, and a tone it can't leaves it plain`() {
    val lines = sequenceOf("# about", "=a\tGroup", "#\t\thash\tkey", "x\tx$light\tex\tletter", "y\t\twhy")
    val group = parseEmoji(lines) { it != "y" && it != "x$dark" }.single()
    assertEquals("a" to "Group", group.key to group.name)
    assertEquals(listOf("#", "x"), group.emoji.map { it.text })
    val x = group.emoji.last()
    assertEquals(listOf("x", "x$light", "x"), listOf("", light, dark).map(x::withTone))
    assertTrue(x.matches("LETT") && x.matches("ex") && !x.matches("hash"))
  }

  @Test
  fun `every language has the same emoji, with a tone's place in each form`() {
    val files = File("src/main/res").listFiles { d -> d.name.startsWith("raw") }!!.map { it.resolve("emoji.txt") }
    assertEquals(4, files.size)
    val sets = files.map { file -> file.useLines { lines -> parseEmoji(lines) { true } } }
    val shape = sets.map { groups -> groups.map { g -> g.key to g.emoji.map { it.text to it.withTone(dark) } } }
    assertEquals(1, shape.distinct().size)
    assertEquals(9, sets[0].size)
    // The tone may be in the middle of an emoji.
    val teacher = sets[0].flatMap { it.emoji }.first { it.text == "\uD83E\uDDD1\u200D\uD83C\uDFEB" }
    assertEquals("\uD83E\uDDD1$dark\u200D\uD83C\uDFEB", teacher.withTone(dark))
  }
}
