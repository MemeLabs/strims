// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.chat.ChatPanels
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The chat's panels beside the layout's video. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class ChatBesideVideoTest {
  @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

  @Composable
  private fun Emotes() = Main(watching, DrawerState(open = true), chat = chatStory(), panels = ChatPanels(emotes = true))

  private fun assertVideoTapCloses(at: Offset) {
    compose.onNodeWithText("Find an emote").assertExists()
    compose.onRoot().performTouchInput { click(Offset(width * at.x, height * at.y)) }
    compose.waitForIdle()
    compose.onNodeWithText("Find an emote").assertDoesNotExist()
  }

  @Test
  @Config(qualifiers = "w844dp-h390dp-land-mdpi")
  fun `a tap on the video closes the emotes`() {
    compose.setContent { Emotes() }
    assertVideoTapCloses(Offset(0.1f, 0.3f))
  }

  @Test
  @Config(qualifiers = "w844dp-h390dp-land-mdpi")
  fun `and with the chat on the left`() {
    compose.setContent { CompositionLocalProvider(LocalChatOnLeft provides true) { Emotes() } }
    assertVideoTapCloses(Offset(0.9f, 0.3f))
  }

  @Test
  @Config(qualifiers = "w390dp-h844dp-port-mdpi")
  fun `and above the chat`() {
    compose.setContent { Emotes() }
    assertVideoTapCloses(Offset(0.5f, 0.1f))
  }
}
