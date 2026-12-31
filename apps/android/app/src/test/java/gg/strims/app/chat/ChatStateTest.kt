// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.ui.chat.parseHighlights
import gg.strims.app.ui.chat.parseMaxLines
import gg.strims.network.v1.directory.Listing
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.Modifier
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.WhisperRecord
import okio.ByteString
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStateTest {
  private val room = Topic(Topic.Type.Room, "room".encodeUtf8())
  private val thread = ChatThread(room, ByteString.EMPTY)

  private fun message(body: String, peer: String = "a", combo: Int = 0, self: Boolean = false) =
    Message(
      body = body,
      peer_key = peer.encodeUtf8(),
      entities =
        Entities(
          emotes = if (combo > 0) listOf(Entities.Emote(name = body, combo = combo)) else emptyList(),
          self_message = if (self) Entities.GenericEntity() else null,
        ),
    )

  private fun ChatThread.say(vararg messages: Message) =
    messages.fold(this) { t, m -> t.add(m, visible = false, maxLines = 4) }

  @Test
  fun aCombosNextMessageReplacesItsLast() {
    val t = thread.say(message("hi"), message("Kappa"), message("Kappa", "b", 2), message("Kappa", "c", 3))
    assertEquals(listOf("hi", "Kappa"), t.messages.map { it.message.body })
    assertEquals(3, t.messages.last().message.entities?.emotes?.single()?.combo)
    assertEquals(1L, t.messages.last().id)
    assertEquals(4, t.unread)
  }

  @Test
  fun oldMessagesGoUnlessTheReaderIsAmongThem() {
    val many = Array(9) { message("$it") }
    assertEquals(listOf("5", "6", "7", "8"), thread.say(*many).messages.map { it.message.body })
    assertEquals(9, thread.copy(reading = true).say(*many).messages.size)
    assertEquals(9, thread.say(*many).messages.map { it.id }.last().toInt() + 1)
  }

  @Test
  fun aRunOfOnePersonsMessagesNamesThemOnce() {
    val m =
      thread
        .copy(reading = true)
        .say(message("1"), message("2"), message("3", "b"), message("4", "b", self = true), message("5", "b"))
        .messages
    assertEquals(listOf(false, true, false, false, false), m.indices.map(m::isContinuation))
  }

  @Test
  fun whispersAreInOrderAndNameTheirNetwork() {
    val records =
      listOf(2L, 1L).map {
        WhisperRecord(id = it, network_key = "n$it".encodeUtf8(), message = Message(server_time = it))
      }
    val t = thread.withWhispers(records)
    assertEquals(listOf(1L, 2L), t.messages.map { it.id })
    assertEquals("n2".encodeUtf8(), t.networkKey)
    val known = "known".encodeUtf8()
    assertEquals(known, thread.copy(networkKey = known).withWhispers(records).networkKey)
  }

  @Test
  fun aDeltaBundleEditsTheAssetsAndAFullOneReplacesThem() {
    val a = Emote(id = 1, name = "a")
    val b = Emote(id = 2, name = "b")
    val assets = RoomAssets() + AssetBundle(emotes = listOf(a, b))
    val delta =
      assets + AssetBundle(is_delta = true, removed_ids = listOf(1), emotes = listOf(b.copy(name = "c")))
    assertEquals(setOf("c"), delta.emotes.keys)
    assertEquals(setOf("a"), (delta + AssetBundle(emotes = listOf(a))).emotes.keys)
  }

  @Test
  fun closingTheActiveThreadActivatesItsNeighbor() {
    val topics = listOf("1", "2", "3").map { Topic(Topic.Type.Room, it.encodeUtf8()) }
    val state = topics.fold(ChatState()) { s, t -> s.open(ChatThread(t, ByteString.EMPTY)) }
    assertEquals(topics[2], state.active)
    assertEquals(topics[1], state.close(topics[2]).active)
    assertEquals(topics[2], state.copy(active = topics[1]).close(topics[1]).active)
    assertNull(topics.fold(state) { s, t -> s.close(t) }.active)
  }

  @Test
  fun aRoomsAssetsSayWhatChanged() {
    val (a, b) = listOf("a", "b").mapIndexed { i, name -> Emote(id = i + 1L, name = name) }
    val wide = Modifier(id = 3, name = "wide")
    val old = RoomAssets() + AssetBundle(emotes = listOf(a, b), modifiers = listOf(wide))
    assertEquals(AssetBundle(is_delta = true, emotes = listOf(a, b), modifiers = listOf(wide)), old.since(RoomAssets()))
    assertEquals(AssetBundle(is_delta = true), old.since(old))
    val c = b.copy(name = "c")
    val delta = old + AssetBundle(is_delta = true, removed_ids = listOf(1), emotes = listOf(c))
    assertEquals(AssetBundle(is_delta = true, removed_ids = listOf(1), emotes = listOf(c)), delta.since(old))
    val new = old + AssetBundle(emotes = listOf(a))
    assertEquals(AssetBundle(is_delta = true, removed_ids = listOf(2, 3)), new.since(old))
    // An id given to a modifier isn't the emote's any more.
    val moved = old + AssetBundle(is_delta = true, removed_ids = listOf(1), modifiers = listOf(wide.copy(id = 1)))
    assertEquals(AssetBundle(emotes = listOf(b), modifiers = listOf(wide, wide.copy(id = 1))), moved.since(old))
    // Of two with one name the later counts.
    val turned = old + AssetBundle(emotes = listOf(b, a), modifiers = listOf(wide))
    assertEquals(AssetBundle(emotes = listOf(b, a), modifiers = listOf(wide)), turned.since(old))
  }

  @Test
  fun aCommandsLastArgumentIsTheRest() {
    val mute = parseCommand("/Mute bob 10m being  rude")!!
    assertEquals("mute", mute.name)
    assertEquals(listOf("bob", "10m", "being  rude"), mute.args(3))
    assertEquals(listOf("bob", ""), parseCommand("/ignore bob")!!.args(2))
    assertEquals("whisper", parseCommand("/w bob hi")!!.name)
    assertNull(parseCommand("hi /me"))
  }

  @Test
  fun aListingsColorIsTheWebs() {
    val media = Listing.Media(swarm_uri = "magnet:?xt=urn:ppspp:LYMOP3GQGK2ILCE2RHHY5DWQPIULVMZGMZHHSU4XPYDEDZJMKPUQ&x.im=2")
    assertEquals(Hsl(198, 79, 48), Listing(media = media).generatedColor())
    assertEquals(Hsl(324, 49, 49), null.generatedColor())
    val dots = { l: Listing? -> l.generatedDots().joinToString("") { if (it) "#" else "." } }
    assertEquals("...#..###", dots(Listing(media = media)))
    assertEquals(".#.#...##", dots(null))
  }

  @Test
  fun focusMayTakeInMentions() {
    val a = "a".encodeUtf8()
    val mention = message("a hi", "b").copy(entities = Entities(nicks = listOf(Entities.Nick(peer_key = a))))
    val config = ChatConfig()
    assertTrue(config.focuses(mention, emptySet()))
    assertTrue(config.focuses(message("x"), setOf(a)))
    assertFalse(config.focuses(mention, setOf(a)))
    assertTrue(config.copy(ui = config.ui.copy(focus_mentioned = true)).focuses(mention, setOf(a)))
  }

  @Test
  fun typedSettingsAreParsed() {
    assertEquals(listOf("strims", "test user"), parseHighlights(" strims,, test user\nstrims "))
    assertEquals(250, parseMaxLines("250 "))
    assertNull(parseMaxLines("0"))
    assertNull(parseMaxLines("many"))
  }

  @Test
  fun aMentionSelectsItsAuthorToo() {
    val (a, b) = listOf("a".encodeUtf8(), "b".encodeUtf8())
    val one = thread.toggleSelected(listOf(a))
    assertEquals(setOf(a), one.selected)
    assertEquals(setOf(a, b), one.toggleSelected(listOf(b, a)).selected)
    assertEquals(setOf(a), one.toggleSelected(listOf(a, a)).selected)
    assertEquals(emptySet<ByteString>(), one.toggleSelected(listOf(a)).selected)
  }

  @Test
  fun ignoredPeopleAreHiddenAndMentionsHighlighted() {
    val self = "me".encodeUtf8()
    val mention = message("me hi").copy(entities = Entities(nicks = listOf(Entities.Nick(peer_key = self))))
    val config = ChatConfig(ignores = setOf("b".encodeUtf8()))
    assertTrue(config.hides(message("x", "b"), RoomAssets()))
    assertFalse(config.hides(message("x"), RoomAssets()))
    // Its last hit names the combo's message.
    assertFalse(config.hides(message("Kappa", "b", 3), RoomAssets()))
    assertTrue(config.highlights(mention, self))
    assertFalse(config.highlights(mention.copy(peer_key = self), self))
  }
}
