// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.width
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.TouchInjectionScope
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performTouchInput
import gg.strims.app.session.JoinedNetwork
import gg.strims.app.session.NetworksState
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class NetworkNavTest {
  @get:Rule val compose = createComposeRule()

  private val calls = mutableListOf<String>()

  @Before
  fun show() {
    val names = listOf("one", "two", "three")
    val networks = names.indices.associate { i -> i + 1L to JoinedNetwork(i + 1L, "$i".encodeUtf8(), names[i], 1) }
    // A held network has a frame loop running, which never goes idle.
    compose.mainClock.autoAdvance = false
    compose.setContent {
      NetworkNav(
        NetworksState(networks),
        { calls += "select $it" },
        { from, to -> calls += "move $from $to" },
        {},
        Modifier.fillMaxHeight().width(NETWORK_NAV_WIDTH),
      )
    }
  }

  private fun touch(gesture: TouchInjectionScope.() -> Unit) =
    compose.onNodeWithContentDescription("one").performTouchInput(gesture)

  /** Held for [ms], moved by [by] and let go. */
  private fun hold(ms: Long, by: Offset = Offset.Zero) {
    touch { down(center) }
    compose.mainClock.advanceTimeBy(ms)
    if (by != Offset.Zero) {
      touch { moveBy(by / 2f) }
      compose.mainClock.advanceTimeByFrame()
      touch { moveBy(by / 2f) }
      compose.mainClock.advanceTimeByFrame()
    }
    touch { up() }
    compose.mainClock.advanceTimeBy(300)
  }

  @Test
  fun `a short hold picks a network up, and dropped off the list it goes back`() {
    hold(150, Offset(0f, 55f))
    assertEquals(listOf("move 0 1"), calls)
    for (off in listOf(Offset(40f, 55f), Offset(0f, 155f), Offset(0f, -55f))) hold(150, off)
    assertEquals(listOf("move 0 1"), calls)
    hold(150, Offset(0f, 145f))
    assertEquals(listOf("move 0 1", "move 0 2"), calls)
  }

  @Test
  fun `a slow tap still opens a network, and a longer hold shows its name`() {
    hold(200)
    assertEquals(listOf("select 1"), calls)
    touch { down(center) }
    compose.mainClock.advanceTimeBy(1_000)
    compose.onNodeWithText("one").assertExists()
    touch { up() }
    compose.mainClock.advanceTimeBy(300)
    assertEquals(listOf("select 1"), calls)
  }
}
