// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import gg.strims.app.player.PlayerState
import gg.strims.app.ui.PlayerActions
import gg.strims.app.ui.StreamActions
import gg.strims.app.ui.VideoMeta
import gg.strims.app.ui.VideoPlayer
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.NetworkListingsItem

internal val playerStories: Map<String, @Composable () -> Unit> =
  mapOf(
    "player_format" to
      {
        val failure = Phrase.Quote("video/mp4;codecs=\"avc1.64001f,mp4a.40.2\"")
        Player(PlayerState(failure = failure, unplayableFormat = true))
      },
    "video_meta" to
      {
        val title = "Late Night Movie Marathon: every film of the trilogy back to back, with a break for the director's commentary"
        val snippet = ListingSnippet(title = title, channel_name = "windowsmoviehouse")
        Column {
          VideoMeta(NetworkListingsItem(snippet = snippet, user_count = 49)) {}
          VideoMeta(NetworkListingsItem(snippet = snippet.copy(title = "watchw.me"), user_count = 1200), full = true) {}
        }
      },
  )

@Composable
private fun Player(state: PlayerState) =
  VideoPlayer(
    null,
    state,
    false,
    PlayerActions({}, {}, object : StreamActions {}, {}, {}),
    Modifier.fillMaxWidth().height(300.dp),
    true,
  )
