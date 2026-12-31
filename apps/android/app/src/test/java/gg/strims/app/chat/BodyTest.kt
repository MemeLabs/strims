// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.node.EmotePiece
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

  @Test
  fun anEmotesNeighborsAreThoseInItsElement() {
    fun emote(start: Int, name: String, vararg modifiers: String) =
      Entities.Emote(bounds(start, start + 1), name, modifiers.toList())
    val entities =
      Entities(
        emotes = listOf(emote(0, "a", "wide"), emote(2, "b"), emote(8, "c"), emote(12, "a")),
        tags = listOf(Entities.Tag(bounds(4, 5), "t")),
        spoilers = listOf(Entities.Spoiler(bounds(6, 11))),
      )
    val nodes = Message(body = "a b t ||c|| a", entities = entities).formatBody(ChatConfig.DEFAULT_UI_CONFIG)
    val pieces = BodyPieces(nodes, listOf("b"))
    fun element(name: String) = EmotePiece.Element(listOf(name))
    assertEquals(
      listOf(
        listOf(
          EmotePiece.Emote("a", listOf("wide")),
          element("chat__hidden_emote"),
          element("chat__message__tag"),
          element("chat__message__spoiler"),
          EmotePiece.Emote("a", emptyList()),
        ),
        listOf(EmotePiece.Emote("c", emptyList())),
      ),
      pieces.groups,
    )
    assertEquals(setOf(0 to 0, 0 to 4, 1 to 0), pieces.places.values.toSet())
  }
}
