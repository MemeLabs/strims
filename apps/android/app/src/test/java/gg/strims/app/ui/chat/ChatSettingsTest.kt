// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import gg.strims.app.chat.ChatConfig
import gg.strims.ppspp.proto.UIConfig.AnimateEmotes
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w400dp-h2000dp")
class ChatSettingsTest {
  @get:Rule val compose = createComposeRule()

  @Test
  fun emotesFollowTheSystemUntilToldOtherwise() {
    var ui by mutableStateOf(ChatConfig.DEFAULT_UI_CONFIG)
    compose.setContent { Column { ChatSettings(ui) { ui = it(ui) } } }
    fun choose(from: String, to: String): AnimateEmotes {
      compose.onNodeWithText(from).performClick()
      compose.onNodeWithText(to).performClick()
      return compose.runOnIdle { ui.animate_emotes }
    }
    assertEquals(AnimateEmotes.ANIMATE_EMOTES_ALWAYS, choose("Follow system", "Always"))
    assertEquals(AnimateEmotes.ANIMATE_EMOTES_NEVER, choose("Always", "Never"))
    assertEquals(AnimateEmotes.ANIMATE_EMOTES_SYSTEM, choose("Never", "Follow system"))
  }
}
