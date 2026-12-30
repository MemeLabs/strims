// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatThread
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr

/** What can be done about someone in the chat. */
@Composable
fun UserMenu(
  user: ChatUser,
  thread: ChatThread,
  config: ChatConfig,
  actions: ChatActions,
  onClose: () -> Unit,
) {
  val peer = user.peerKey
  val topic = thread.topic
  val highlighted = peer in config.highlights
  val ignored = peer in config.ignores
  val then = { f: () -> Unit ->
    onClose()
    f()
  }
  Dialog(onClose) {
    Column(Modifier.width(260.dp).clip(RoundedCornerShape(3.2.dp)).background(Colors.chatMenu)) {
      Text(user.nick, Modifier.padding(16.dp, 14.dp, 16.dp, 6.dp), color = Colors.chatMenuHeading)
      Row(Modifier.padding(horizontal = 10.dp), Arrangement.spacedBy(0.dp)) {
        for ((name, color) in tagColors) {
          val chosen = config.tags[peer]?.color == name
          val label =
            if (chosen) tr(R.string.chat_user_untag) else tr(R.string.chat_user_tagColor, "color" to colorName(name))
          Box(
            Modifier.size(34.dp)
              .semantics { contentDescription = label }
              .clickable(role = Role.Button) {
                then { actions.setTag(topic, user.nick, peer, name.takeUnless { chosen }) }
              },
            Alignment.Center,
          ) {
            val ring = if (chosen) Modifier.border(2.dp, Color.White, CircleShape) else Modifier
            Box(Modifier.size(22.dp).clip(CircleShape).background(color).then(ring))
          }
        }
      }
      MenuItem(if (highlighted) tr(R.string.chat_user_unhighlight) else tr(R.string.chat_user_highlight)) {
        then { actions.setHighlighted(topic, user.nick, peer, !highlighted) }
      }
      MenuItem(if (ignored) tr(R.string.chat_user_unignore) else tr(R.string.chat_user_ignore)) {
        then { actions.setIgnored(topic, user.nick, peer, !ignored) }
      }
      MenuItem(tr(R.string.chat_user_whisper)) { then { actions.openWhispers(peer, thread.networkKey, user.nick) } }
    }
  }
}

@Composable
private fun colorName(color: String): String =
  when (color) {
    "red" -> tr(R.string.common_color_red)
    "orange" -> tr(R.string.common_color_orange)
    "green" -> tr(R.string.common_color_green)
    "purple" -> tr(R.string.common_color_purple)
    "blue" -> tr(R.string.common_color_blue)
    "yellow" -> tr(R.string.common_color_yellow)
    else -> color
  }

@Composable
internal fun MenuItem(label: String, onClick: () -> Unit) =
  Text(
    label,
    Modifier.width(260.dp).clickable(role = Role.Button, onClick = onClick).padding(16.dp, 13.dp),
    size = 14.4.sp,
    color = Colors.chatMenuText,
  )
