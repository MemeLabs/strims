// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.view.View
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.chat.ChatPanels

/** The layout's shapes. Those named tablet_ are for a tablet's screen. */
internal val shellStories: Map<String, @Composable () -> Unit> =
  mapOf(
    "player_left" to { OnLeft { Playing() } },
    "player_left_emotes" to
      {
        OnLeft { Main(watching, DrawerState(open = true), chat = chatStory(), panels = ChatPanels(emotes = true)) }
      },
    "player_typing" to { Typing { Playing() } },
    "tablet_directory" to { Playing(open = false) },
    "tablet_player" to { Playing() },
    "tablet_player_left" to { OnLeft { Playing() } },
    "tablet_player_typing" to { Typing { Playing() } },
  )

@Composable
private fun Playing(open: Boolean = true) = Main(watching, DrawerState(open = open), chat = chatStory())

@Composable
private fun OnLeft(content: @Composable () -> Unit) =
  CompositionLocalProvider(LocalChatOnLeft provides true, content = content)

/** The room a keyboard takes up, without one. */
@Composable
private fun Typing(content: @Composable () -> Unit) {
  val view = LocalView.current
  val height = with(LocalDensity.current) { 200.dp.roundToPx() }
  LaunchedEffect(view) {
    val parent = view.parent as View
    val ime = Insets.of(0, 0, 0, height)
    ViewCompat.setOnApplyWindowInsetsListener(parent) { _, insets ->
      WindowInsetsCompat.Builder(insets).setInsets(WindowInsetsCompat.Type.ime(), ime).build()
    }
    ViewCompat.dispatchApplyWindowInsets(parent, WindowInsetsCompat.Builder().build())
  }
  content()
}
