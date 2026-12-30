// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.network.v1.directory.NetworkListingsItem
import java.util.Locale
import kotlinx.coroutines.delay

val VIDEO_META_HEIGHT = 85.dp

/** Seconds as h:mm:ss; a start ahead of this clock reads 0:00:00. */
internal fun formatRuntime(seconds: Long): String {
  val s = seconds.coerceAtLeast(0)
  return String.format(Locale.ROOT, "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
}

/** The channel, title and audience of the stream that is playing. */
@Composable
fun VideoMeta(item: NetworkListingsItem, onToggleHeight: () -> Unit) {
  val snippet = item.snippet
  Column(Modifier.fillMaxWidth().height(VIDEO_META_HEIGHT).background(Colors.layoutPlayer)) {
    Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.videoMetaBorder))
    Row(
      Modifier.fillMaxWidth().weight(1f).padding(horizontal = 9.6.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      SnippetImage(snippet?.channel_logo, Modifier.size(64.dp).clip(CircleShape))
      Column(Modifier.weight(1f).padding(start = 16.dp), Arrangement.spacedBy(3.dp)) {
        if (!snippet?.title.isNullOrEmpty()) Text(snippet.title, size = 17.6.sp, maxLines = 1)
        if (!snippet?.channel_name.isNullOrEmpty()) Text(snippet.channel_name, maxLines = 1)
      }
      Icon(Icons.user, Modifier.size(22.4.dp), Colors.videoMetaViewers)
      Text(
        formatNumber(item.user_count.toLong()),
        Modifier.padding(end = 9.6.dp),
        color = Colors.videoMetaViewers,
      )
      if (snippet != null && snippet.start_time != 0L) {
        Text(runtime(snippet.start_time), Modifier.padding(end = 9.6.dp))
      }
      Box(
        Modifier.size(32.dp)
          .semantics { contentDescription = "Toggle player height" }
          .clickable(role = Role.Button, onClick = onToggleHeight),
        Alignment.Center,
      ) {
        Icon(Icons.height, Modifier.size(22.4.dp), Colors.videoMetaToggle)
      }
    }
  }
}

@Composable
private fun runtime(startTime: Long): String {
  var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
  LaunchedEffect(Unit) {
    while (true) {
      delay(1000 - System.currentTimeMillis() % 1000)
      now = System.currentTimeMillis()
    }
  }
  return formatRuntime(now / 1000 - startTime)
}
