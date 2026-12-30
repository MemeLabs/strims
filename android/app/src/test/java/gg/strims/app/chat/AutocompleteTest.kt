// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.Modifier
import gg.strims.ppspp.proto.Tag
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

class AutocompleteTest {
  private val assets =
    RoomAssets() +
      AssetBundle(
        emotes = listOf(Emote(id = 1, name = "PepeLaugh"), Emote(id = 2, name = "Pepega")),
        modifiers = listOf(Modifier(id = 3, name = "wide")),
        tags = listOf(Tag(id = 4, name = "nsfw")),
      )

  private fun at(text: String, cursor: Int = text.length) =
    complete(text, cursor, listOf("bob", "petra"), assets, ROOM_COMMANDS)

  private fun values(text: String) = at(text)?.suggestions?.map { it.value }

  @Test
  fun aWordCompletesByItsStartAndAMarkedOneByAnyPart() {
    assertEquals(listOf("Pepega", "PepeLaugh", "petra"), values("hi pe"))
    assertEquals(listOf("PepeLaugh"), values("hi :laugh"))
    assertEquals(listOf("bob"), values("@o"))
    assertEquals(listOf("mute", "unmute"), values("/mut"))
    assertNull(values("hi /mut"))
    assertNull(values(""))
  }

  @Test
  fun modifiersFollowOnlyAnEmote() {
    assertEquals(listOf("wide"), values("PepeLaugh:w"))
    assertNull(values("word:w"))
    assertNull(values("https://strims.gg:w"))
    assertNull(values("`pe"))
  }

  @Test
  fun aSuggestionReplacesTheWordAndItsMark() {
    val text = "hi :laugh"
    val c = at(text)!!
    assertEquals("hi PepeLaugh " to 13, c.apply(text, c.suggestions[0]))
    val mid = "hi pepel there"
    val m = at(mid, 8)!!
    assertEquals("hi PepeLaugh there" to 12, m.apply(mid, m.suggestions[0]))
    assertFalse(at("hi petra")!!.useful)
  }
}
