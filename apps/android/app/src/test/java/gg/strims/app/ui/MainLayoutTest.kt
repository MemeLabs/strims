// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.requiredSize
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
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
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
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
import coil3.ImageLoader
import coil3.SingletonImageLoader
import coil3.intercept.Interceptor
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.ListingSnippetImage
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.type.Image
import kotlin.coroutines.EmptyCoroutineContext
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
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

  private fun snippet(id: Long): ListingSnippet {
    val thumbnail = ListingSnippetImage(image = Image(data_ = "$id".encodeUtf8()))
    return ListingSnippet(title = "stream $id", channel_name = "channel $id", thumbnail = thumbnail)
  }

  private var listings by
    mutableStateOf(
      (1L..30).map { DirectoryItem(Network(id = 1), NetworkListingsItem(id = it, snippet = snippet(it))) }
    )
  private val drawer = DrawerState()
  private var player by mutableStateOf(PlayerState())
  private var left by mutableStateOf(false)
  private var size by mutableStateOf(DpSize.Unspecified)
  private var chats = 0
  private var signedIn by mutableStateOf(true)
  private lateinit var view: View
  private val opened = mutableListOf<Long>()
  private val viewports = mutableListOf<Int>()

  private fun show() =
    compose.setContent {
      view = LocalView.current
      if (!signedIn) return@setContent
      Box(Modifier.requiredSize(size)) {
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
            stream = remember {
              object : StreamActions {
                override fun setViewport(width: Int, height: Int) {
                  viewports += width
                }
              }
            },
            onClose = { player = PlayerState() },
            nav = { Box(it) },
            network = null,
            onHome = {},
            chat = { _, modifier ->
              remember { chats++ }
              BoxWithConstraints(modifier.fillMaxHeight().testTag("chat")) { Box(Modifier.requiredSize(maxWidth)) }
            },
            drawer = drawer,
            controlsVisible = true,
            onSwapSides = { left = !left },
          )
        }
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
    drawer.open = false
    compose.waitForIdle()
    play(2)
    compose.waitForIdle()
    assertEquals(860f * 9 / 16, video().height.value, 1f)
    tap("Close")
    compose.waitForIdle()
    assertTrue(drawer.open)
    assertEquals(1280.dp, chat().width)
  }

  @Test
  fun `a video of any shape fits, in any room`() {
    show()
    play(1)
    for ((ratio, height) in listOf(0.01f to 715f, 40f to 21.5f)) {
      player = player.copy(aspectRatio = ratio)
      compose.waitForIdle()
      assertEquals(height, video().height.value, 1f)
    }
    for (small in listOf(DpSize(300.dp, 100.dp), DpSize(80.dp, 60.dp), DpSize(60.dp, 80.dp), DpSize(1.dp, 1.dp))) {
      size = small
      compose.waitForIdle()
      assertTrue("$small", video().height <= small.height)
    }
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
    viewports.clear()
    press(KeyEvent.KEYCODE_C)
    assertEquals(1280.dp, chat().width)
    compose.onNodeWithContentDescription("Video").assertIsNotDisplayed()
    assertTrue("$viewports", viewports.all { it <= 860 })
  }

  private fun back() {
    compose.runOnUiThread { (view.context as ComponentActivity).onBackPressedDispatcher.onBackPressed() }
    compose.waitForIdle()
  }

  @Test
  fun `an embed's page and chat are kept as the layout changes about them`() {
    val twitch = Listing.Embed(Listing.Embed.Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM, "strims")
    player = PlayerState(DirectoryItem(Network(id = 1), NetworkListingsItem(listing = Listing(embed = twitch))))
    drawer.open = true
    size = DpSize(1280.dp, 800.dp)
    show()
    compose.waitForIdle()
    val page = web(view.rootView)!!
    val kept = { what: String ->
      compose.waitForIdle()
      assertSame(what, page, web(view.rootView))
      assertTrue(what, page.isAttachedToWindow)
      assertEquals(what, 1, chats)
    }
    press(KeyEvent.KEYCODE_Y)
    kept("swapped")
    size = DpSize(600.dp, 800.dp)
    kept("turned")
    for (key in listOf(KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_C)) {
      press(key)
      kept("after key $key upright")
    }
    size = DpSize(1280.dp, 800.dp)
    kept("turned back")
    assertEquals(1280.dp, chat().width)
    val at = IntArray(2).also(page::getLocationInWindow)
    assertTrue("beside chat alone at ${at[0]}", at[0] >= 1280)
    press(KeyEvent.KEYCODE_C)
    kept("beside chat")
    tap("Full screen")
    kept("full screen")
    back()
    kept("out of full screen")
    drawer.open = false
    kept("closed")
  }

  private fun web(view: View): WebView? =
    view as? WebView ?: (view as? ViewGroup)?.let { g -> (0 until g.childCount).firstNotNullOfOrNull { web(g.getChildAt(it)) } }

  @Test
  fun `a stream opened from outside shows over search, with its video`() {
    show()
    play(1)
    press(KeyEvent.KEYCODE_C)
    drawer.open = false
    compose.waitForIdle()
    search("stream")
    press(KeyEvent.KEYCODE_C)
    press(KeyEvent.KEYCODE_C)
    back()
    field().assertDoesNotExist()
    assertTrue(drawer.open)
    drawer.open = false
    compose.waitForIdle()
    tap("Search")
    compose.runOnUiThread { drawer.reveal() }
    compose.waitForIdle()
    field().assertDoesNotExist()
    assertEquals(860.dp, video().width)
    tap("Full screen")
    compose.waitForIdle()
    assertTrue(drawer.covered)
    compose.runOnUiThread { drawer.reveal() }
    compose.waitForIdle()
    assertFalse(drawer.covered)
    assertEquals(860.dp, video().width)
  }

  @Test
  fun `the directory keeps still under the drawer and catches up as it closes`() {
    var loads = 0
    SingletonImageLoader.setUnsafe { context ->
      ImageLoader.Builder(context)
        .coroutineContext(EmptyCoroutineContext)
        .components { add(Interceptor { loads++; it.proceed() }) }
        .build()
    }
    show()
    compose.waitForIdle()
    val first = loads
    assertTrue(first > 0)
    drawer.open = true
    compose.waitForIdle()
    listings = listings.map { it.copy(item = it.item.copy(snippet = snippet(it.item.id + 100))) }
    compose.waitForIdle()
    assertEquals(first, loads)
    drawer.open = false
    compose.waitForIdle()
    assertEquals(2 * first, loads)
    compose.onNodeWithContentDescription("stream 101").assertExists()
  }

  @Test
  fun `a screen reader finds only what is on top`() {
    show()
    val tile = compose.onNodeWithContentDescription("stream 2")
    val footer = compose.onNodeWithContentDescription("Settings")
    drawer.open = true
    compose.waitForIdle()
    tile.assertDoesNotExist()
    footer.assertDoesNotExist()
    drawer.open = false
    compose.waitForIdle()
    tile.assertExists()
    tap("Search")
    compose.waitForIdle()
    for (node in listOf(tile, footer, compose.onNodeWithTag("chat"))) node.assertDoesNotExist()
  }

  @Test
  fun `the layout's keys are alt's alone`() {
    show()
    play(1)
    compose.waitForIdle()
    val before = chat()
    val alt = KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON
    for (key in listOf(KeyEvent.KEYCODE_Y, KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_C)) {
      for (more in listOf(KeyEvent.META_CTRL_ON, KeyEvent.META_SHIFT_ON, KeyEvent.META_META_ON)) press(key, alt or more)
      press(key, 0)
      assertEquals(before, chat())
    }
  }

  @Test
  @Config(qualifiers = "w1280dp-h1000dp-land-mdpi")
  fun `the layout suits any window, and follows as it's resized`() {
    show()
    play(1)
    for ((window, beside) in
      listOf(
        DpSize(600.dp, 900.dp) to false,
        DpSize(900.dp, 600.dp) to true,
        DpSize(400.dp, 400.dp) to false,
        DpSize(600.dp, 500.dp) to true,
        DpSize(599.dp, 500.dp) to false,
      )) {
      size = window
      compose.waitForIdle()
      assertEquals(1, chats)
      if (beside) {
        assertEquals("$window", DpRect(window.width - 260.dp, 0.dp, window.width, window.height), chat())
        assertEquals("$window", window.width - 260.dp, video().width)
      } else {
        assertEquals("$window", window.width, chat().width)
        assertEquals("$window", video().bottom, chat().top)
        assertEquals("$window", window.height, chat().bottom)
        assertTrue("$window", video().height <= window.height * 0.41f)
      }
    }
  }

  private fun cancelTop() = compose.onNodeWithText("Cancel").getBoundsInRoot().top

  @Test
  fun `search closed and opened again at once stays open where it was`() {
    show()
    search("stream 7")
    val rest = cancelTop()
    compose.mainClock.autoAdvance = false
    fun partWay() {
      compose.waitForIdle()
      compose.mainClock.advanceTimeBy(80)
      assertTrue(cancelTop() > rest)
    }
    repeat(3) {
      compose.onNodeWithText("Cancel").performSemanticsAction(SemanticsActions.OnClick)
      partWay()
      compose.onNode(hasContentDescription("Search") and !hasSetTextAction())
        .performSemanticsAction(SemanticsActions.OnClick)
      partWay()
    }
    compose.mainClock.autoAdvance = true
    compose.waitForIdle()
    field().assertTextContains("stream 7")
    assertEquals(rest, cancelTop())
  }

  private fun press(key: Int, meta: Int = KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON) {
    for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
      val event = KeyEvent(0, 0, action, key, 0, meta)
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
    val rest = cancelTop()
    val drag = { from: Float, to: Float, ms: Long ->
      compose.onRoot().performTouchInput { swipe(Offset(200f, from), Offset(200f, to), ms) }
      compose.waitForIdle()
    }
    drag(600f, 300f, 1_000)
    drag(300f, 500f, 1_000)
    field().assertExists()
    drag(300f, 420f, 2_000)
    field().assertExists()
    assertEquals(rest, cancelTop())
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
    result(1).assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.Selected))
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
