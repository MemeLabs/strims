// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.LinkedProfileList
import gg.strims.app.ui.Loading
import gg.strims.app.ui.MainLayout
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.chat.ChatPane
import gg.strims.app.ui.chat.ChatPanels
import gg.strims.app.ui.chat.MenuTab
import gg.strims.auth.v1.LinkedProfile
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT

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
    setContent { stories.getValue(story ?: "login")() }
  }
}

private val stories: Map<String, @Composable () -> Unit> =
  mapOf(
    "login" to { LandingPage { ProfileForm("Log in", "Create profile", {}, {}) } },
    "login_validation" to
      { LandingPage { ProfileForm("Log in", "Create profile", {}, {}, initiallySubmitted = true) } },
    "login_profiles" to
      {
        LandingPage {
          LinkedProfileList(
            listOf(
              LinkedProfile(1, "test_user"),
              LinkedProfile(2, "jbpratt", "wss://strims.gg"),
              LinkedProfile(3, "a_very_long_name_20c", "wss://next.strims.gg"),
            ),
            {}, {}, {},
          )
        }
      },
    "loading" to { Loading() },
    "directory" to { Main(PlayerState(), DrawerState()) },
    "player" to { Main(PlayerState(source = listings[0], playing = true), DrawerState(open = true), true) },
    "player_buffering" to { Main(PlayerState(source = listings[0]), DrawerState(open = true)) },
    "player_failed" to
      {
        Main(
          PlayerState(source = listings[0], failure = "This device can't decode the stream's video."),
          DrawerState(open = true),
          true,
        )
      },
    "chat" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory()) },
    "chat_rooms" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = ChatPanels(rooms = true)) },
    "chat_settings" to
      {
        val panels = ChatPanels(rooms = true, tab = MenuTab.Settings)
        Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = panels)
      },
    "chat_dots" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory(USER_PRESENCE_INDICATOR_DOT)) },
    "chat_arrays" to
      { Main(PlayerState(), DrawerState(open = true), chat = chatStory(USER_PRESENCE_INDICATOR_ARRAY)) },
    "chat_emotes" to
      { Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = ChatPanels(emotes = true)) },
  )

@Composable
private fun Main(
  state: PlayerState,
  drawer: DrawerState,
  controls: Boolean = false,
  chat: ChatState = ChatState(),
  panels: ChatPanels = ChatPanels(),
) =
  MainLayout(
    listings,
    null,
    state,
    {},
    {},
    {},
    {},
    chat = { d, modifier -> ChatPane(chat, storyRooms, NoChatActions, d, modifier, panels) },
    remember { drawer },
    controls,
  )

private object NoChatActions : ChatActions

private val listings =
  listOf(
      listing(1, "watchw.me", "windowsmoviehouse", 5, 49),
      listing(2, "First Stream on AngelThump!", "harkdan", 0, 42),
      listing(3, "TSM Buddha - Long Buddha - NoPixel 3.0", "buddha", 19_400, 7),
    )
    .map { DirectoryItem(Network(id = 1, name = "streams"), it) }

private fun listing(id: Long, title: String, channel: String, viewers: Long, users: Int) =
  NetworkListingsItem(
    id = id,
    snippet = ListingSnippet(title = title, channel_name = channel, user_count = viewers),
    user_count = users,
  )
