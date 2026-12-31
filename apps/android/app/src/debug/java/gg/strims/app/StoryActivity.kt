// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.CompositionLocalProvider
import gg.strims.app.ui.chat.Emotes
import gg.strims.app.ui.chat.LocalEmotes

/**
 * Shows one screen with fixed data, as the web's storybook does:
 * adb shell am start -n gg.strims.app/.StoryActivity -e story login
 */
class StoryActivity : ComponentActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    val story = intent.getStringExtra("story")
    setContent {
      CompositionLocalProvider(LocalEmotes provides emotes) { stories.getValue(story ?: "login")() }
    }
  }

  companion object {
    /** The emotes the stories show, in place of a chat's own. */
    var emotes: Emotes? = null
  }
}
