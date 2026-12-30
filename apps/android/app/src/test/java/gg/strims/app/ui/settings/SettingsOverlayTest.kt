// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.activity.ComponentActivity
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import okio.ByteString
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class SettingsOverlayTest {
  @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

  private val open = mutableStateOf(true)
  private var closed = 0
  private val pulls = mutableListOf<Boolean>()

  private val restoration = StateRestorationTester(compose)

  @Before
  fun show() {
    val silent =
      object : Transport {
        override fun send(bytes: ByteString) {}

        override fun close() {}
      }
    val scope = CoroutineScope(Dispatchers.Unconfined)
    val frontend = Frontend(RpcClient { silent })
    restoration.setContent {
      SettingsOverlay(open.value, frontend, scope, ChatOnLeft(false) {}, { closed++ }, Page.Appearance, pulls::add)
    }
  }

  /** A drag slow enough to be no swipe. */
  private fun drag(from: Offset, by: Offset) {
    compose.onRoot().performTouchInput {
      down(from)
      repeat(20) {
        advanceEventTime(50)
        moveBy(by / 20f)
      }
      advanceEventTime(200)
      move()
      up()
    }
    compose.waitForIdle()
  }

  private fun assertNav(open: Boolean) =
    compose.onNodeWithContentDescription("Close menu").run { if (open) assertExists() else assertDoesNotExist() }

  private fun back() {
    compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
    compose.waitForIdle()
  }

  @Test
  fun `the sections open by a drag from their edge, not from the page`() {
    drag(Offset(200f, 500f), Offset(180f, 0f))
    assertNav(open = false)
    drag(Offset(5f, 500f), Offset(60f, 0f))
    assertNav(open = false)
    drag(Offset(5f, 500f), Offset(160f, 0f))
    assertNav(open = true)
    drag(Offset(100f, 500f), Offset(-140f, 0f))
    assertNav(open = false)
  }

  @Test
  fun `the title pulls the settings down and closes them far enough`() {
    val title = compose.onNodeWithText("Settings")
    drag(Offset(200f, 25f), Offset(0f, 150f))
    assertEquals(0, closed)
    title.assertIsDisplayed()
    assertEquals(listOf(true, false), pulls)
    assertEquals(0f, compose.onNodeWithContentDescription("Close settings").fetchSemanticsNode().positionInRoot.y)
    drag(Offset(200f, 25f), Offset(0f, 260f))
    assertEquals(1, closed)
  }

  @Test
  fun `back goes to the sections and then out`() {
    back()
    assertNav(open = true)
    assertEquals(0, closed)
    back()
    assertEquals(1, closed)
  }

  @Test
  fun `the settings are where they were in a new window`() {
    back()
    restoration.emulateSavedInstanceStateRestore()
    assertNav(open = true)
    back()
    assertEquals(1, closed)
  }
}
