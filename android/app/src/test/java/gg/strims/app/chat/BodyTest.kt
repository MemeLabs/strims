// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import org.junit.Assert.assertEquals
import org.junit.Test

class BodyTest {
  private fun bounds(start: Int, end: Int) = Entities.Bounds(start, end)

  private fun List<BodyNode>.show(): String =
    joinToString("") {
      when (it) {
        is BodyNode.Text -> it.text
        is BodyNode.Entity -> "<" + it.kind::class.simpleName + " " + it.children.show() + ">"
      }
    }

  private fun show(body: String, entities: Entities) =
    Message(body = body, entities = entities).formatBody(ChatConfig.DEFAULT_UI_CONFIG).show()

  @Test
  fun entitiesNestAndCountCodePoints() {
    val entities =
      Entities(
        emojis = listOf(Entities.Emoji(bounds(0, 1))),
        emotes = listOf(Entities.Emote(bounds(5, 10), name = "Kappa")),
        spoilers = listOf(Entities.Spoiler(bounds(2, 13))),
      )
    assertEquals(
      "<Emoji \uD83D\uDC4B> <Spoiler || <Emote Kappa> ||> x",
      show("\uD83D\uDC4B || Kappa || x", entities),
    )
  }

  @Test
  fun anEntityCutByAnotherIsDropped() {
    val entities =
      Entities(
        code_blocks = listOf(Entities.CodeBlock(bounds(0, 5))),
        tags = listOf(Entities.Tag(bounds(3, 8)), Entities.Tag(bounds(6, 99))),
      )
    assertEquals("<Code `abc`> def", show("`abc` def", entities))
  }

  @Test
  fun aSelfMessageShowsOnlyWhatItSays() {
    assertEquals("<Self waves>", show("/me waves", Entities(self_message = Entities.GenericEntity(bounds(4, 9)))))
  }

  @Test
  fun marksAreTrimmedAndLongLinksShortened() {
    val nodes = listOf(BodyNode.Text("|| a"), BodyNode.Text("b ||"))
    assertEquals("ab", nodes.trimMarks('|').show())
    assertEquals(71, shortenLink("https://strims.gg/" + "x".repeat(90)).length)
  }
}
