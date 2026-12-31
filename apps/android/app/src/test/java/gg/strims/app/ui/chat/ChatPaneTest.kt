// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.view.accessibility.AccessibilityManager
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.click
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.hasAnyDescendant
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatMessage
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.RoomListing
import gg.strims.app.chat.Topic
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.network.v1.directory.FrontendGetListingResponse
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.DirectoryRef
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.awaitCancellation
import okio.ByteString
import okio.ByteString.Companion.encodeUtf8
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w844dp-h390dp-land-mdpi")
class ChatPaneTest {
  @get:Rule val compose = createComposeRule()

  private val network = "network".encodeUtf8()
  private val room = Topic(Topic.Type.Room, "room".encodeUtf8())
  private val listing = Listing(embed = Listing.Embed(id = "a"))
  private var videoTaps = 0
  private val emotes = Emotes(reading = EmptyCoroutineContext)
  private var whispered = ""
  private var opened: DirectoryItem? = null
  private val state = mutableStateOf(chat())

  private fun chat(): ChatState {
    val image = EmoteImage("?".encodeUtf8(), EmoteFileType.FILE_TYPE_PNG, 32, 32, EmoteScale.EMOTE_SCALE_1X)
    val emotes =
      listOf("Kappa", "Keepo").mapIndexed { i, name -> Emote(id = i + 1L, name = name, images = listOf(image)) }
    val message =
      Message(
        body = "hello",
        nick = "ann",
        peer_key = "ann".encodeUtf8(),
        viewed_listing = DirectoryRef(7, network, listing),
      )
    return ChatState()
      .open(
        ChatThread(
          room,
          network,
          "lobby",
          open = true,
          messages = listOf(ChatMessage(1, message)),
          assets = RoomAssets() + AssetBundle(emotes = emotes),
        )
      )
  }

  @After fun close() = emotes.close()

  private val actions =
    object : ChatActions {
      override fun openWhispers(peer: ByteString, networkKey: ByteString, alias: String) {
        whispered = alias
      }

      override suspend fun getListing(ref: DirectoryRef): FrontendGetListingResponse {
        if (ref.directory_id != 7L) awaitCancellation()
        return FrontendGetListingResponse(ref.directory_id, listing, ListingSnippet(title = "A stream"), user_count = 1)
      }
    }

  /** The chat [width] dp wide at the right, or on the [left], beside a video if that leaves room for one. */
  private fun show(
    width: Int,
    panels: ChatPanels = ChatPanels(),
    drawer: DrawerState = DrawerState(open = true),
    left: Boolean = false,
  ) = compose.setContent {
    val outside = remember { OutsideTouches() }
    CompositionLocalProvider(LocalOutsideTouches provides outside, LocalChatOnLeft provides left, LocalEmotes provides emotes) {
      Row(Modifier.fillMaxSize()) {
        val video = @Composable {
          Box(Modifier.weight(1f).fillMaxHeight().outsideChat(outside).testTag("video").clickable { videoTaps++ })
        }
        if (!left) video()
        ChatPane(
          state.value,
          listOf(RoomListing(3, "Net", network, room.key, "lobby", 1)),
          actions,
          drawer,
          Modifier.width(width.dp),
          panels,
          onOpen = { opened = it },
        )
        if (left) video()
      }
    }
  }

  private fun described(label: String) = compose.onNodeWithContentDescription(label)

  private fun tapVideo() = compose.onNodeWithTag("video").performTouchInput { click(Offset(20f, 200f)) }

  /** The composer's button, whose label the menu's first category has too. */
  private fun toggleEmotes() = compose.onAllNodesWithContentDescription("Emotes").onFirst().performClick()

  @Test
  fun `its emotes stop while something lies over it`() {
    val drawer = DrawerState(open = true)
    show(400, drawer = drawer)
    for (covered in listOf(true, false)) {
      drawer.covered = covered
      assertEquals(covered, compose.runOnIdle { emotes.covered })
    }
  }

  @Test
  @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
  fun `a tap outside the emote menu closes it, and its button does too`() {
    show(400)
    toggleEmotes()
    described("Kappa").assertExists()
    toggleEmotes()
    described("Kappa").assertDoesNotExist()
    toggleEmotes()
    described("Message").performClick()
    described("Kappa").assertDoesNotExist()
    toggleEmotes()
    tapVideo()
    described("Kappa").assertDoesNotExist()
    assertEquals(1, videoTaps)
  }

  @Test
  fun `the emote menu takes touches beyond a narrow chat, and puts emotes in its message`() {
    show(260, ChatPanels(emotes = true))
    val emote = described("Kappa").getBoundsInRoot()
    assertTrue(emote.right < 584.dp)
    described("Kappa").performClick()
    described("Keepo").performClick()
    compose.onNodeWithText("Kappa Keepo ").assertExists()
    assertEquals(0, videoTaps)
  }

  @Test
  fun `the emote menu of a chat on the left lies over the video beside it`() {
    show(260, ChatPanels(emotes = true), left = true)
    val close = described("Close emotes").getBoundsInRoot()
    assertTrue(close.left > 260.dp)
    described("Close emotes").performTouchInput { click() }
    described("Kappa").assertDoesNotExist()
    assertEquals(0, videoTaps)
  }

  @Test
  fun `the emote menu of a chat on the left is at its left where the layout is wide`() {
    show(844, ChatPanels(emotes = true), left = true)
    assertTrue(described("Close emotes").getBoundsInRoot().right < 500.dp)
  }

  @Test
  @Config(qualifiers = "w844dp-h170dp-land-mdpi")
  fun `someone's menu scrolls where it doesn't fit`() {
    show(400)
    compose.onNodeWithText("hello", substring = true).performTouchInput { longClick(Offset(12f, 12f)) }
    compose.onNodeWithText("Whisper").performScrollTo().performClick()
    assertEquals("ann", whispered)
  }

  @Test
  fun `the emote menu keeps its search until that is tapped`() {
    show(400, ChatPanels(emotes = true))
    described("Find an emote").performTextInput("kee")
    described("Kappa").assertDoesNotExist()
    described("Close emotes").performClick()
    described("Emotes").performClick()
    described("Keepo").assertExists()
    described("Kappa").assertDoesNotExist()
    described("Find an emote").performClick()
    described("Kappa").assertExists()
    described("Find an emote").performTextInput("zzzz")
    compose.onNodeWithText("EMOTES").assertDoesNotExist()
  }

  @Test
  fun `chat beside the room menu works and leaves it, and the video closes it`() {
    show(700, ChatPanels(rooms = true))
    described("Whispers").assertExists()
    compose.onNodeWithText("Whispers").assertExists()
    described("lobby").performClick()
    // The composer runs on under the menu.
    described("Message").performTouchInput { click(centerLeft) }
    described("Message").performTextInput("typed")
    compose.onNodeWithText("typed").assertExists()
    described("Whispers").assertExists()
    tapVideo()
    compose.mainClock.advanceTimeBy(1_000)
    described("Whispers").assertDoesNotExist()
  }

  @Test
  @Config(qualifiers = "w844dp-h200dp-land-mdpi")
  fun `the header hides where the keyboard leaves little height`() {
    show(400)
    described("Emotes").assertExists()
    described("lobby").assertDoesNotExist()
  }

  @Test
  fun `someone's menu opens at the finger, with their stream`() {
    show(400)
    compose.onNodeWithText("hello", substring = true).performTouchInput { longClick(Offset(12f, 12f)) }
    compose.onNodeWithText("A stream").performClick()
    assertEquals(Network(3, "Net", network), opened?.network)
    assertEquals(listing, opened?.item?.listing)
    assertEquals(7L, opened?.item?.id)
    compose.onNodeWithText("Highlight").assertDoesNotExist()
  }

  @Test
  fun `someone's menu drops a stream they have left for another`() {
    show(400)
    compose.onNodeWithText("hello", substring = true).performTouchInput { longClick(Offset(12f, 12f)) }
    compose.onNodeWithText("A stream").assertExists()
    val next = Message(body = "bye", peer_key = "ann".encodeUtf8(), viewed_listing = DirectoryRef(8, network, listing))
    val thread = state.value.activeThread!!
    val messages = thread.messages + ChatMessage(2, next)
    state.value = state.value.copy(threads = mapOf(room to thread.copy(messages = messages)))
    compose.onNodeWithText("Highlight").assertExists()
    compose.onNodeWithText("A stream").assertDoesNotExist()
  }

  @Test
  fun `only a room with something unread can be marked read`() {
    show(400)
    described("lobby").performTouchInput { longClick() }
    compose.onNodeWithText("Mark as read").assertIsNotEnabled()
  }

  @Test
  fun `icons past the row's end loop, and closing one keeps the rest in place`() {
    val topics = List(12) { Topic(Topic.Type.Room, "$it".encodeUtf8()) }
    topics.forEach { state.value = state.value.open(ChatThread(it, network, "r${it.key.utf8()}")) }
    show(400)
    fun left(label: String) = compose.onNodeWithContentDescription(label).getBoundsInRoot().left
    val first = left("lobby")
    assertTrue(left("r0") > first)
    compose.onAllNodes(isRoot()).onFirst().performTouchInput {
      down(Offset(600f, 26f))
      moveBy(Offset(100f, 0f))
      repeat(5) { moveBy(Offset(0f, 0f), 100) }
      up()
    }
    compose.waitForIdle()
    // The last room is now before the first, and starts the row.
    val leading = listOf("r11", "r10").first { runCatching { left(it) }.getOrNull() == first }
    state.value = state.value.close(room)
    compose.waitForIdle()
    assertEquals(first, left(leading))
    // Without the first, the next takes its place.
    state.value = state.value.close(Topic(Topic.Type.Room, leading.drop(1).encodeUtf8()))
    compose.waitForIdle()
    assertEquals(first, left(if (leading == "r10") "r11" else "r0"))
  }

  @Test
  fun `icons don't loop for a screen reader`() {
    val manager = RuntimeEnvironment.getApplication().getSystemService(AccessibilityManager::class.java)
    shadowOf(manager).setTouchExplorationEnabled(true)
    repeat(12) { i ->
      state.value = state.value.open(ChatThread(Topic(Topic.Type.Room, "$i".encodeUtf8()), network, "r$i"))
    }
    show(400)
    val row = compose.onNode(hasScrollToIndexAction() and hasAnyDescendant(hasContentDescription("lobby")))
    row.performScrollToIndex(12)
    described("r11").assertExists()
    assertThrows(AssertionError::class.java) { row.performScrollToIndex(13) }
  }

  @Test
  @Config(qualifiers = "w844dp-h200dp-land-mdpi")
  fun `icons keep their place while the header is hidden`() {
    val topics = List(12) { Topic(Topic.Type.Room, "$it".encodeUtf8()) }
    topics.forEach { state.value = state.value.open(ChatThread(it, network, "r${it.key.utf8()}")) }
    val drawer = DrawerState()
    show(400, drawer = drawer)
    fun left(label: String) = compose.onNodeWithContentDescription(label).getBoundsInRoot().left
    val first = left("lobby")
    compose.onAllNodes(isRoot()).onFirst().performTouchInput {
      down(Offset(600f, 26f))
      moveBy(Offset(-100f, 0f))
      repeat(5) { moveBy(Offset(0f, 0f), 100) }
      up()
    }
    compose.waitForIdle()
    val leading = listOf("r0", "r1").first { left(it) == first }
    drawer.open = true
    compose.waitForIdle()
    described(leading).assertDoesNotExist()
    drawer.open = false
    compose.waitForIdle()
    assertEquals(first, left(leading))
  }

  @Test
  fun `the emote menu takes the layout where the chat is short`() {
    fun place(w: Int, h: Int, chatW: Int, chatH: Int) = placeEmoteMenu(DpSize(w.dp, h.dp), DpSize(chatW.dp, chatH.dp))
    assertEquals(EmoteMenuPlace(370.dp, 500.dp, 60.dp), place(390, 844, 390, 844))
    assertEquals(EmoteMenuPlace(370.dp, 438.dp, 60.dp), place(390, 844, 390, 500))
    assertEquals(EmoteMenuPlace(370.dp, 480.dp, 10.dp), place(390, 500, 390, 250))
    assertEquals(EmoteMenuPlace(480.dp, 370.dp, 10.dp), place(844, 390, 260, 390))
    assertEquals(EmoteMenuPlace(794.dp, 130.dp, 10.dp), place(844, 150, 260, 150))
    assertEquals(EmoteMenuPlace(380.dp, 500.dp, 60.dp), place(1280, 800, 420, 800))
  }

  @Test
  fun `only a quick flick up closes a room`() {
    assertTrue(flicksAway(-40f, -900f, 100))
    assertFalse(flicksAway(-40f, -900f, 400))
    assertFalse(flicksAway(-40f, -100f, 100))
    assertFalse(flicksAway(-10f, -900f, 100))
    assertFalse(flicksAway(40f, 900f, 100))
  }

  @Test
  fun `a menu opens away from the window's edges`() {
    fun at(x: Float, y: Float) =
      AtPoint(Offset(x, y))
        .calculatePosition(IntRect(10, 20, 390, 800), IntSize(400, 800), LayoutDirection.Ltr, IntSize(300, 200))
    assertEquals(IntOffset(30, 40), at(20f, 20f))
    assertEquals(IntOffset(40, 520), at(330f, 700f))
    assertEquals(IntOffset(0, 40), at(200f, 20f))
    // As when the screen has turned since the touch.
    assertEquals(IntOffset(100, 600), at(900f, 1200f))
  }
}
