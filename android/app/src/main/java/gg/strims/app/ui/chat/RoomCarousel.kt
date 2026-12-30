// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import coil3.compose.AsyncImage
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Text
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import kotlin.math.roundToInt

/** The open threads, by their icons or the first letters of their names. */
@Composable
fun RoomCarousel(state: ChatState, actions: ChatActions, modifier: Modifier) =
  LazyRow(modifier.fillMaxHeight()) {
    items(state.topics, key = { "${it.type}${it.key.hex()}" }) { topic ->
      state.threads[topic]?.let { Gem(it, topic == state.active, actions) }
    }
  }

@Composable
private fun Gem(thread: ChatThread, active: Boolean, actions: ChatActions) {
  val topic = thread.topic
  val closeAt = with(LocalDensity.current) { (-25).dp.toPx() }
  var drag by remember { mutableFloatStateOf(0f) }
  var menu by remember { mutableStateOf(false) }
  val radius by animateDpAsState(if (active) 9.6.dp else 18.dp)
  Box(Modifier.width(44.dp).fillMaxHeight()) {
    if (active) {
      Box(
        Modifier.align(Alignment.TopCenter)
          .offset(y = (-4).dp)
          .size(24.dp, 8.dp)
          .background(Colors.navIndicator, RoundedCornerShape(2.dp))
      )
    }
    Box(
      Modifier.align(Alignment.Center)
        .offset { IntOffset(0, drag.coerceAtMost(0f).roundToInt()) }
        .size(36.dp)
        .clip(RoundedCornerShape(radius))
        .background(Color(0xFF008000))
        .draggable(
          rememberDraggableState { drag += it },
          Orientation.Vertical,
          onDragStopped = {
            if (drag < closeAt) actions.close(topic)
            drag = 0f
          },
        )
        .semantics {
          contentDescription = thread.label
          selected = active
        }
        .combinedClickable(
          role = Role.Tab,
          onLongClickLabel = tr(R.string.chat_rooms_options),
          onLongClick = { menu = true },
        ) {
          actions.activate(topic)
        },
      Alignment.Center,
    ) {
      BasicText(
        thread.label.take(2),
        style = textStyle(12.8.sp, Color.White).copy(shadow = Shadow(Color.Black, Offset.Zero, 8f)),
      )
      thread.icon?.let { AsyncImage(remember(it.data_) { it.data_.toByteArray() }, null, Modifier.fillMaxSize()) }
    }
    if (thread.unread > 0) {
      Box(
        Modifier.align(Alignment.BottomEnd)
          .padding(bottom = 5.dp)
          .clip(CircleShape)
          .background(Colors.badge)
          .padding(horizontal = 5.dp, vertical = 1.dp)
      ) {
        Text(if (thread.unread > 100) "100+" else "${thread.unread}", size = 9.6.sp, color = Color.White)
      }
    }
    if (menu) {
      Popup(
        Alignment.TopStart,
        offset = with(LocalDensity.current) { IntOffset(0, 48.dp.roundToPx()) },
        onDismissRequest = { menu = false },
        properties = PopupProperties(focusable = true),
      ) {
        Column(Modifier.background(Colors.chatMenu, RoundedCornerShape(3.2.dp))) {
          MenuItem(tr(R.string.chat_rooms_markRead)) {
            menu = false
            actions.markRead(topic)
          }
          MenuItem(tr(R.string.common_close)) {
            menu = false
            actions.close(topic)
          }
        }
      }
    }
  }
}
