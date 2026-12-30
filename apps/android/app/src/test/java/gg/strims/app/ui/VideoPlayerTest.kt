// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.layout.size
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.click
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import gg.strims.app.player.CaptionKind
import gg.strims.app.player.CastDevice
import gg.strims.app.player.CastState
import gg.strims.app.player.PlayerState
import gg.strims.app.player.Rendition
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class VideoPlayerTest {
  @get:Rule val compose = createComposeRule()

  private val tv = CastDevice("1", "TV")
  private val renditions =
    listOf(Rendition("a", "", "avc1.1", 1280, 720, main = true), Rendition("b", "", "avc1.1", 854, 480))
  private val state = mutableStateOf(PlayerState(playing = true, qualities = renditions, quality = "a"))
  private val calls = mutableListOf<String>()

  private val stream =
    object : StreamActions {
      override fun cycleCaptions() {
        calls += "captions"
      }

      override fun pickQuality(id: String?) {
        calls += "quality $id"
      }

      override fun cast(device: CastDevice?) {
        calls += "cast ${device?.name}"
      }

      override fun stopCasting() {
        calls += "stop"
      }
    }

  @Before
  fun show() =
    compose.setContent {
      val actions = PlayerActions({ calls += "play" }, { calls += "mute" }, stream, { calls += "fullscreen" }, {})
      VideoPlayer(null, state.value, false, actions, Modifier.size(390.dp, 220.dp))
    }

  private fun video() = compose.onNodeWithContentDescription("Video")

  private fun tap(label: String) = compose.onNodeWithContentDescription(label).performClick()

  @Test
  fun `a double tap toggles full screen, and a tap doesn't`() {
    video().performTouchInput { click(topCenter) }
    compose.mainClock.advanceTimeBy(1_000)
    assertEquals(emptyList<String>(), calls)
    video().performTouchInput { doubleClick(topCenter) }
    compose.waitForIdle()
    assertEquals(listOf("fullscreen"), calls)
  }

  @Test
  fun `the quality menu picks a rendition or gives the choice back`() {
    video().performTouchInput { click(topCenter) }
    tap("Quality")
    compose.onNodeWithText("Auto (720p H.264)").assertExists()
    compose.onNodeWithText("480p H.264").performClick()
    compose.onNodeWithText("480p H.264").assertDoesNotExist()
    state.value = state.value.copy(quality = "b", pickedQuality = "b")
    tap("Quality")
    compose.onNodeWithText("Auto").performClick()
    assertEquals(listOf("quality b", "quality null"), calls)
  }

  @Test
  fun `buttons show for what the stream and the network have`() {
    state.value = PlayerState(playing = true)
    video().performTouchInput { click(topCenter) }
    for (label in listOf("Quality", "Captions off", "Cast")) {
      compose.onNodeWithContentDescription(label).assertDoesNotExist()
    }
    state.value = PlayerState(playing = true, captionKinds = CaptionKind.entries, cast = CastState(listOf(tv)))
    tap("Captions off")
    tap("Cast")
    compose.onNodeWithText("TV").performClick()
    assertEquals(listOf("captions", "cast TV"), calls)
  }
}
