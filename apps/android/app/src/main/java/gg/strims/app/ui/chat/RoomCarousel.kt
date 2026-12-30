// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.os.SystemClock
import android.view.accessibility.AccessibilityManager
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.gestures.snapping.SnapPosition
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.Topic
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Text
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import kotlin.math.roundToInt

private val GAP = 4.dp

/** How many times over a row that loops has its icons, starting from the middle. */
private const val LOOPS = 1000

/** Whether a drag of an icon [dy] dp from rest closes it: a flick up, [velocity] dp/s, let go after [ms]. */
internal fun flicksAway(dy: Float, velocity: Float, ms: Long): Boolean = dy < -20 && velocity < -500 && ms < 250

/** Where the carousel was last, and with which rooms. */
class CarouselPlace {
  internal var last: Pair<LazyListState, List<Topic>>? = null
}

/** Whether a screen reader reads what is touched, and swipes from each thing to the next. */
@Composable
private fun touchExploration(): Boolean {
  val manager = LocalContext.current.getSystemService(AccessibilityManager::class.java)
  return produceState(manager.isTouchExplorationEnabled, manager) {
      val listener = AccessibilityManager.TouchExplorationStateChangeListener { value = it }
      manager.addTouchExplorationStateChangeListener(listener)
      awaitDispose { manager.removeTouchExplorationStateChangeListener(listener) }
    }
    .value
}

/** The open threads, by their icons or the first letters of their names, in a loop if they don't all fit. */
@Composable
fun RoomCarousel(state: ChatState, actions: ChatActions, place: CarouselPlace, modifier: Modifier) =
  BoxWithConstraints(modifier.fillMaxHeight()) {
    val topics = state.topics
    if (topics.isEmpty()) return@BoxWithConstraints
    val shown = (maxWidth / 52.dp).roundToInt().coerceAtLeast(1)
    val slot = (maxWidth - GAP * (shown - 1)) / shown
    // A screen reader would never come to a loop's end.
    val loops = topics.size > shown && !touchExploration()
    // The first in view stays so as others open and close; without it, the next does.
    val list =
      remember(place, topics, loops) {
        val first =
          place.last?.let { (list, before) ->
            val i = Snapshot.withoutReadObservation { list.firstVisibleItemIndex } % before.size
            (before.drop(i) + before.take(i)).firstOrNull { it in topics }
          }
        val start = (if (loops) topics.size * (LOOPS / 2) else 0) + topics.indexOf(first).coerceAtLeast(0)
        LazyListState(start).also { place.last = it to topics }
      }
    LazyRow(
      Modifier.fillMaxSize(),
      list,
      horizontalArrangement = Arrangement.spacedBy(GAP),
      flingBehavior = rememberSnapFlingBehavior(list, SnapPosition.Start),
    ) {
      items(if (loops) topics.size * LOOPS else topics.size) { i ->
        val topic = topics[i % topics.size]
        key(topic) {
          Box(Modifier.width(slot), Alignment.Center) {
            state.threads[topic]?.let { Gem(it, topic == state.active, actions) }
          }
        }
      }
    }
  }

@Composable
private fun Gem(thread: ChatThread, active: Boolean, actions: ChatActions) {
  val topic = thread.topic
  val density = LocalDensity.current
  val slop = LocalViewConfiguration.current.touchSlop
  var drag by remember { mutableFloatStateOf(0f) }
  var held by remember { mutableLongStateOf(0) }
  val touch = remember { LastTouch() }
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
        .background(if (thread.icon == null) Color(0xFF008000) else Color.Transparent)
        .record(touch)
        .draggable(
          rememberDraggableState { drag += it },
          Orientation.Vertical,
          onDragStarted = { held = SystemClock.uptimeMillis() },
          onDragStopped = { velocity ->
            val away =
              with(density) {
                // The first of the drag, which told it from a tap, isn't in it.
                flicksAway((drag - slop).toDp().value, velocity.toDp().value, SystemClock.uptimeMillis() - held)
              }
            if (away) actions.close(topic)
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
      val icon = thread.icon
      if (icon == null) {
        BasicText(
          thread.label.take(2),
          style = textStyle(12.8.sp, Color.White).copy(shadow = Shadow(Color.Black, Offset.Zero, 8f)),
        )
      } else {
        val data = remember(icon.data_) { icon.data_.toByteArray() }
        AsyncImage(data, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
      }
      if (menu) {
        ContextMenu(touch, { menu = false }) {
          MenuItem(tr(R.string.chat_rooms_markRead), enabled = thread.unread > 0) {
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
  }
}
