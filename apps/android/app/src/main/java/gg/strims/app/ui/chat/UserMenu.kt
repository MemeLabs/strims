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
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.chosenColor
import gg.strims.app.chat.generatedColor
import gg.strims.app.chat.watchedBy
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.SnippetImage
import gg.strims.app.ui.Text
import gg.strims.app.ui.formatNumber
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import gg.strims.network.v1.directory.FrontendGetListingResponse
import gg.strims.ppspp.proto.Message.DirectoryRef

/** What can be done about someone in the chat, and the stream they watch. */
@Composable
internal fun UserMenu(
  user: ChatUser,
  thread: ChatThread,
  config: ChatConfig,
  actions: ChatActions,
  touch: LastTouch,
  onOpen: (DirectoryRef, FrontendGetListingResponse) -> Unit,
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
  ContextMenu(touch, onClose) {
    thread.watchedBy(peer)?.let { ref ->
      key(ref) { WatchedStream(ref, actions) { then { onOpen(ref, it) } } }
    }
    Tags(config.tags[peer]?.color) { color -> then { actions.setTag(topic, user.nick, peer, color) } }
    MenuItem(if (highlighted) tr(R.string.chat_user_unhighlight) else tr(R.string.chat_user_highlight)) {
      then { actions.setHighlighted(topic, user.nick, peer, !highlighted) }
    }
    MenuItem(if (ignored) tr(R.string.chat_user_unignore) else tr(R.string.chat_user_ignore)) {
      then { actions.setIgnored(topic, user.nick, peer, !ignored) }
    }
    MenuItem(tr(R.string.chat_user_whisper)) { then { actions.openWhispers(peer, thread.networkKey, user.nick) } }
  }
}

@Composable
private fun WatchedStream(ref: DirectoryRef, actions: ChatActions, onOpen: (FrontendGetListingResponse) -> Unit) {
  val listing by produceState<FrontendGetListingResponse?>(null, ref) { value = actions.getListing(ref) }
  val found = listing ?: return
  val snippet = found.snippet ?: return
  Row(
    Modifier.fillMaxWidth()
      .clickable(role = Role.Button) { onOpen(found) }
      .padding(horizontal = 12.8.dp, vertical = 6.4.dp),
    Arrangement.spacedBy(12.8.dp),
    Alignment.CenterVertically,
  ) {
    val rounded = RoundedCornerShape(3.2.dp)
    Box(Modifier.width(106.dp).background(ref.color(), rounded).padding(3.2.dp)) {
      SnippetImage(snippet.thumbnail, Modifier.fillMaxWidth().aspectRatio(16f / 9).clip(rounded))
      val audience =
        tr(
          if (snippet.live) R.string.directory_viewerCount else R.string.directory_viewCount,
          "count" to snippet.user_count,
          "shown" to formatNumber(snippet.user_count),
        )
      Row(
        Modifier.align(Alignment.BottomStart).semantics(mergeDescendants = true) { contentDescription = audience },
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Icon(Icons.user, Modifier.size(16.dp), Color.White)
        BasicText(
          formatNumber(found.user_count.toLong()),
          style = textStyle(color = Color.White).copy(shadow = Shadow(Color.Black, Offset.Zero, 6f)),
        )
      }
    }
    Column {
      Row(verticalAlignment = Alignment.CenterVertically) {
        SnippetImage(snippet.channel_logo, Modifier.padding(end = 3.2.dp).size(22.4.dp).clip(CircleShape))
        Text(snippet.channel_name, color = Colors.contextMenuItem, maxLines = 1)
      }
      Text(snippet.title, color = Colors.contextMenuItem, maxLines = 1)
    }
  }
}

/** The color of a listing everywhere it's named. */
private fun DirectoryRef.color(): Color =
  chosenColor?.let { Color(it or 0xFF000000.toInt()) }
    ?: listing.generatedColor().let { (hue, saturation, lightness) ->
      Color.hsl(hue.toFloat() % 360, saturation / 100f, lightness / 100f)
    }

@Composable
private fun Tags(current: String?, onTag: (String?) -> Unit) =
  Row(Modifier.fillMaxWidth().padding(start = 12.8.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
    Text(tr(R.string.chat_user_tag), Modifier.weight(1f).padding(end = 16.dp), color = Colors.contextMenuItem)
    Swatch(tr(R.string.chat_user_untag), { onTag(null) }) {
      Icon(Icons.close, Modifier.size(18.dp), Colors.contextMenuIcon)
    }
    for ((name, color) in tagColors) {
      Swatch(tr(R.string.chat_user_tagColor, "color" to colorName(name)), { onTag(name) }) {
        val ring = if (current == name) Modifier.border(2.dp, Color.White, CircleShape) else Modifier
        Box(Modifier.size(18.dp).background(color, CircleShape).then(ring))
      }
    }
  }

@Composable
private fun Swatch(label: String, onClick: () -> Unit, content: @Composable () -> Unit) =
  Box(
    Modifier.size(30.dp, 40.dp)
      .semantics { contentDescription = label }
      .clickable(role = Role.Button, onClick = onClick),
    Alignment.Center,
  ) {
    content()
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
