// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.view.KeyEvent
import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.test.swipe
import androidx.compose.ui.unit.DpRect
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers

private const val TABLET = "w1280dp-h800dp-land-mdpi"
private const val PHONE = "w390dp-h844dp-port-mdpi"

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = TABLET)
class MainLayoutTest {
  @get:Rule val compose = createComposeRule()

  private val listings =
    (1L..30).map { id ->
      val snippet = ListingSnippet(title = "stream $id", channel_name = "channel $id")
      DirectoryItem(Network(id = 1), NetworkListingsItem(id = id, snippet = snippet))
    }
  private val drawer = DrawerState()
  private var player by mutableStateOf(PlayerState())
  private var left by mutableStateOf(false)
  private var signedIn by mutableStateOf(true)
  private lateinit var view: View
  private val opened = mutableListOf<Long>()

  private fun show() =
    compose.setContent {
      view = LocalView.current
      if (!signedIn) return@setContent
      CompositionLocalProvider(LocalChatOnLeft provides left) {
        MainLayout(
          listings,
          null,
          player,
          onOpen = {
            opened += it.item.id
            player = PlayerState(source = it, playing = true)
          },
          onTogglePlaying = {},
          onToggleMuted = {},
          stream = remember { object : StreamActions {} },
          onClose = { player = PlayerState() },
          nav = { Box(it) },
          network = null,
          onHome = {},
          chat = { _, modifier -> Box(modifier.fillMaxHeight().testTag("chat")) },
          drawer = drawer,
          controlsVisible = true,
          onSwapSides = { left = !left },
        )
      }
    }

  private fun play(id: Int) =
    compose.onNodeWithContentDescription("stream $id").performSemanticsAction(SemanticsActions.OnClick)

  private fun tap(label: String) = compose.onNodeWithContentDescription(label).performClick()

  private fun video(): DpRect = compose.onNodeWithContentDescription("Video").getBoundsInRoot()

  private fun chat(): DpRect = compose.onNodeWithTag("chat").getBoundsInRoot()

  private fun field() = compose.onNode(hasSetTextAction())

  private fun result(id: Int) = compose.onNode(hasText("channel $id") and hasClickAction())

  private fun search(text: String) {
    tap("Search")
    field().performTextInput(text)
    compose.waitForIdle()
  }

  @Test
  fun `the video keeps its shape beside a wide screen's chat, on either side`() {
    show()
    play(1)
    compose.waitForIdle()
    assertEquals(420.dp, chat().width)
    assertEquals(860.dp, chat().left)
    assertEquals(860f * 9 / 16, video().height.value, 1f)
    left = true
    compose.waitForIdle()
    assertEquals(0.dp, chat().left)
    assertEquals(420.dp, video().left)
  }

  @Test
  fun `each listing opened starts at its normal height, and closing one leaves chat open`() {
    show()
    play(1)
    tap("Toggle player height")
    compose.waitForIdle()
    assertEquals(800.dp, video().height)
    play(2)
    compose.waitForIdle()
    assertEquals(860f * 9 / 16, video().height.value, 1f)
    tap("Close")
    compose.waitForIdle()
    assertTrue(drawer.open)
    assertEquals(1280.dp, chat().width)
  }

  @Test
  fun `signing out takes the video along`() {
    show()
    play(1)
    compose.waitForIdle()
    player = PlayerState()
    signedIn = false
    compose.waitForIdle()
    compose.onNodeWithTag("chat").assertDoesNotExist()
  }

  @Test
  fun `the layout's keys work with nothing focused`() {
    show()
    play(1)
    press(KeyEvent.KEYCODE_Y)
    assertEquals(0.dp, chat().left)
    press(KeyEvent.KEYCODE_R)
    compose.onNodeWithTag("chat").assertIsNotDisplayed()
    assertEquals(1280.dp, video().width)
    assertTrue(drawer.covered)
    press(KeyEvent.KEYCODE_R)
    press(KeyEvent.KEYCODE_C)
    assertEquals(1280.dp, chat().width)
    compose.onNodeWithContentDescription("Video").assertDoesNotExist()
  }

  private fun press(key: Int) {
    for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
      val event = KeyEvent(0, 0, action, key, 0, KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON)
      compose.runOnUiThread {
        // As the window does with a key.
        if (!view.rootView.dispatchKeyEvent(event)) {
          ReflectionHelpers.callInstanceMethod<View>(
            view.rootView,
            "dispatchUnhandledKeyEvent",
            ReflectionHelpers.ClassParameter.from(KeyEvent::class.java, event),
          )
        }
      }
    }
    compose.waitForIdle()
  }

  @Test
  @Config(qualifiers = PHONE)
  fun `a search keeps its text when cancelled, until a result is opened`() {
    show()
    search("stream 7")
    compose.onNodeWithText("Cancel").performClick()
    compose.waitForIdle()
    tap("Search")
    field().assertTextContains("stream 7")
    result(7).performClick()
    compose.waitForIdle()
    assertEquals(listOf(7L), opened)
    drawer.open = false
    compose.waitForIdle()
    tap("Search")
    result(7).assertDoesNotExist()
  }

  @Test
  @Config(qualifiers = PHONE)
  fun `search closes when its list is pulled down past its top`() {
    show()
    search("stream")
    val drag = { from: Float, to: Float, ms: Long ->
      compose.onRoot().performTouchInput { swipe(Offset(200f, from), Offset(200f, to), ms) }
      compose.waitForIdle()
    }
    drag(600f, 300f, 1_000)
    drag(300f, 500f, 1_000)
    field().assertExists()
    drag(300f, 420f, 2_000)
    field().assertExists()
    assertEquals(0.dp, compose.onNodeWithText("Cancel").getBoundsInRoot().top)
    drag(300f, 700f, 2_000)
    field().assertDoesNotExist()
    tap("Search")
    drag(300f, 390f, 60)
    field().assertDoesNotExist()
    assertFalse(drawer.open)
  }

  @Test
  @Config(qualifiers = PHONE)
  fun `the arrow keys choose a result and enter opens it`() {
    show()
    search("stream 1")
    fun type(key: Key) = field().performKeyInput { pressKey(key) }
    result(1).assertIsNotSelected()
    type(Key.DirectionDown)
    result(1).assertIsSelected()
    type(Key.Tab)
    result(10).assertIsSelected()
    type(Key.DirectionUp)
    type(Key.DirectionUp)
    result(19).assertIsSelected()
    type(Key.Enter)
    compose.waitForIdle()
    assertEquals(listOf(19L), opened)
  }
}
