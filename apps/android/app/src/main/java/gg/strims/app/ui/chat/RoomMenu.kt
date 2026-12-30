// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.icu.text.SimpleDateFormat
import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.RoomListing
import gg.strims.app.ui.Colors
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr
import java.text.NumberFormat
import java.util.Calendar
import java.util.Date
import kotlin.math.roundToInt
import kotlinx.coroutines.launch
import okio.ByteString

enum class MenuTab(internal val icon: ImageVector, @param:StringRes internal val label: Int) {
  Rooms(Icons.chat, R.string.chat_rooms_title),
  Whispers(Icons.users, R.string.chat_drawers_whispers),
  Settings(Icons.settings, R.string.chat_drawers_settings),
}

/** The rooms and whispers to open, and settings, slid over the chat from the right; [locked], it stays. */
@Composable
fun RoomMenu(
  open: Boolean,
  locked: Boolean,
  state: ChatState,
  rooms: List<RoomListing>,
  actions: ChatActions,
  drawer: DrawerState,
  initialTab: MenuTab,
  onClose: () -> Unit,
) = BoxWithConstraints(Modifier.fillMaxSize().clipToBounds()) {
  val width = if (locked) maxWidth else minOf(maxWidth - 10.dp, 420.dp)
  val widthPx = with(LocalDensity.current) { width.toPx() }
  val mirrored = LocalChatOnLeft.current
  val outward = if (mirrored) -1 else 1
  // How far off its edge the menu is, of its width.
  val away = remember { Animatable(if (open) 0f else 1f) }
  LaunchedEffect(open) { away.animateTo(if (open) 0f else 1f, tween(200)) }
  if (!open && away.value == 1f) return@BoxWithConstraints

  BackHandler(open && !locked && drawer.open, onClose)
  val scope = rememberCoroutineScope()
  val swipe =
    Modifier.draggable(
      rememberDraggableState {
        scope.launch { away.snapTo((away.value + it * outward / widthPx).coerceIn(0f, 1f)) }
      },
      Orientation.Horizontal,
      onDragStopped = { velocity ->
        if (away.value > 0.4f || velocity * outward > widthPx) onClose() else away.animateTo(0f, tween(200))
      },
    )
  // The menu's own drags are read here, where nothing moves under the finger.
  Box(
    Modifier.align(if (mirrored) Alignment.CenterStart else Alignment.CenterEnd)
      .width(width)
      .fillMaxHeight()
      .then(if (open && !locked) swipe else Modifier)
  ) {
    Column(
      Modifier.fillMaxSize()
        .offset { IntOffset((away.value * widthPx * outward).roundToInt(), 0) }
        .shadow(8.dp)
        .background(Colors.chatMenu)
        .pointerInput(Unit) {}
    ) {
      var tab by rememberSaveable { mutableStateOf(initialTab) }
      Row(Modifier.fillMaxWidth().height(51.dp), verticalAlignment = Alignment.CenterVertically) {
        val close = @Composable {
          if (locked) DrawerToggle(drawer)
          else
            IconButton(
              if (mirrored) Icons.drawerOpen else Icons.drawerClose,
              tr(R.string.chat_rooms_closeMenu),
              onClick = onClose,
            )
        }
        if (mirrored) Box(Modifier.weight(1f)) else close()
        for (t in MenuTab.entries.let { if (mirrored) it.reversed() else it }) {
          Tab(t.icon, tr(t.label), wide = width > 400.dp, t == tab) { tab = t }
        }
        if (mirrored) close()
      }
      Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.chatTabBorder))
      Column(
        Modifier.weight(1f)
          .fillMaxWidth()
          .verticalScroll(rememberScrollState())
          .padding(horizontal = 16.dp, vertical = 9.6.dp)
      ) {
        when (tab) {
          MenuTab.Rooms -> {
            Heading(tr(R.string.chat_rooms_title).uppercase())
            Rooms(rooms) {
              actions.openRoom(it)
              onClose()
            }
          }
          MenuTab.Whispers -> Whispers(state, actions, onClose)
          MenuTab.Settings -> ChatSettings(state.config.ui, actions::configure)
        }
      }
    }
  }
}

@Composable
private fun Tab(icon: ImageVector, label: String, wide: Boolean, active: Boolean, onClick: () -> Unit) =
  Row(
    Modifier.padding(horizontal = 1.6.dp)
      .height(36.dp)
      .widthIn(min = 38.dp)
      .background(
        if (active) Colors.chatTabActive else Colors.chatMenu,
        RoundedCornerShape(3.2.dp),
      )
      .semantics {
        contentDescription = label
        selected = active
      }
      .clickable(role = Role.Tab, onClick = onClick)
      .padding(horizontal = 9.6.dp),
    Arrangement.spacedBy(6.4.dp),
    Alignment.CenterVertically,
  ) {
    val color = if (active) Colors.text else Colors.chatMenuMuted
    Icon(icon, Modifier.size(18.dp), color)
    if (wide) Text(label, color = color)
  }

@Composable
private fun Heading(text: String) = Text(text, size = 17.6.sp, color = Colors.chatMenuHeading)

@Composable
private fun Rooms(rooms: List<RoomListing>, onOpen: (RoomListing) -> Unit) {
  if (rooms.isEmpty()) {
    Text(tr(R.string.chat_rooms_empty), Modifier.padding(top = 9.6.dp), 14.4.sp, Colors.chatMenuMuted)
  }
  for (listed in rooms.groupBy { it.networkId }.values) {
    Row(Modifier.fillMaxWidth()) {
      Text(listed[0].networkName, Modifier.weight(0.4f).padding(top = 9.6.dp), color = Colors.chatMenuHeading)
      Column(Modifier.weight(0.6f)) {
        for (room in listed) {
          Row(
            Modifier.fillMaxWidth()
              .clickable(role = Role.Button) { onOpen(room) }
              .padding(top = 9.6.dp, bottom = 2.dp),
            verticalAlignment = Alignment.Bottom,
          ) {
            Text(room.name, Modifier.weight(1f, fill = false), color = Colors.chatMenuText)
            Text(" \u2014 ", color = Colors.chatMenuText)
            Text(NumberFormat.getInstance().format(room.userCount), size = 14.4.sp, color = Colors.chatMenuMuted)
            Icon(Icons.user, Modifier.size(14.4.dp), Colors.chatMenuMuted)
          }
        }
      }
    }
  }
}

@Composable
private fun Whispers(state: ChatState, actions: ChatActions, onClose: () -> Unit) {
  LaunchedEffect(Unit) { actions.refreshChatters() }
  val networks = state.chatters.associate { it.peerKey to it.networkKey }
  if (state.whispers.isNotEmpty()) Heading(tr(R.string.chat_drawers_whispers).uppercase())
  var deleting by remember { mutableStateOf<ByteString?>(null) }
  for ((peer, thread) in state.whispers.entries.sortedByDescending { it.value.last_message_time }) {
    // Someone who left can still be read, and written to once back.
    val network = networks[peer]
    val touch = remember(peer) { LastTouch() }
    Row(
      Modifier.fillMaxWidth()
        .record(touch)
        .combinedClickable(
          role = Role.Button,
          onLongClickLabel = tr(R.string.common_delete),
          onLongClick = { deleting = peer },
        ) {
          actions.openWhispers(peer, network ?: ByteString.EMPTY, thread.alias)
          onClose()
        }
        .padding(top = 9.6.dp, bottom = 2.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      Box(
        Modifier.size(9.6.dp)
          .background(if (network != null) Colors.chatOnline else Colors.chatOffline, CircleShape)
      )
      Row(Modifier.weight(1f).padding(horizontal = 6.4.dp), Arrangement.spacedBy(6.4.dp), Alignment.CenterVertically) {
        Text(thread.alias, Modifier.weight(1f, fill = false), color = Colors.chatMenuText)
        if (thread.unread_count > 0) Text("(${thread.unread_count})", size = 14.4.sp, color = Colors.chatMenuMuted)
      }
      Text(formatThreadTime(thread.last_message_time), color = Colors.chatMenuText)
      if (deleting == peer) {
        ContextMenu(touch, { deleting = null }) {
          MenuItem(tr(R.string.chat_whispers_deleteThread)) {
            deleting = null
            actions.deleteWhispers(peer)
          }
        }
      }
    }
  }
  if (state.whispers.isNotEmpty()) Box(Modifier.height(16.dp))
  val strangers = state.chatters.filter { it.peerKey !in state.whispers }
  if (strangers.isNotEmpty()) Heading(tr(R.string.chat_whispers_chatters).uppercase())
  for (chatter in strangers) {
    Text(
      chatter.alias,
      Modifier.fillMaxWidth()
        .clickable(role = Role.Button) {
          actions.openWhispers(chatter.peerKey, chatter.networkKey, chatter.alias)
          onClose()
        }
        .padding(top = 9.6.dp, bottom = 2.dp),
      color = Colors.chatMenuText,
    )
  }
}

/** The time of day today, the date before, and with the year when that isn't this one. */
private fun formatThreadTime(millis: Long): String {
  val now = Calendar.getInstance()
  val then = Calendar.getInstance().apply { timeInMillis = millis }
  val sameYear = now[Calendar.YEAR] == then[Calendar.YEAR]
  val pattern =
    when {
      sameYear && now[Calendar.DAY_OF_YEAR] == then[Calendar.DAY_OF_YEAR] -> "h:mm a"
      sameYear -> "MMM dd"
      else -> "M/d/yy"
    }
  return SimpleDateFormat(pattern).format(Date(millis))
}
