// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.platform.ViewConfiguration
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.zIndex
import coil3.compose.AsyncImage
import gg.strims.app.R
import gg.strims.app.session.JoinedNetwork
import gg.strims.app.session.NetworksState
import gg.strims.type.Image
import java.text.NumberFormat
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

val NETWORK_NAV_WIDTH = 60.dp
private val ITEM_HEIGHT = 50.dp
private val LIST_PADDING = 10.dp
private const val MAX_PEERS = 500
private const val HOLD_MS = 120L

/** The slot an item dragged [drag] slots from slot [from] of [count] is over. */
fun dragTarget(from: Int, drag: Float, count: Int): Int = (from + drag.roundToInt()).coerceIn(0, count - 1)

@Stable
private class Reorder {
  var id by mutableStateOf<Long?>(null)
  var drag by mutableFloatStateOf(0f)
  /** How far it has been moved out to the side. */
  var aside by mutableFloatStateOf(0f)
  /** Once the item has been moved, not only held. */
  var moved by mutableStateOf(false)
  /** Once it's been held long enough not to be a tap. */
  var held by mutableStateOf(false)

  fun reset(id: Long? = null) {
    this.id = id
    drag = 0f
    aside = 0f
    moved = false
    held = false
  }
}

/** The profile's networks, dragged into order after a short hold, or held longer to show a name. */
@Composable
fun NetworkNav(
  state: NetworksState,
  onSelect: (Long) -> Unit,
  onMove: (Int, Int) -> Unit,
  onAdd: () -> Unit,
  modifier: Modifier = Modifier,
) {
  val networks = state.ordered
  val scroll = rememberScrollState()
  val reorder = remember { Reorder() }
  val itemPx = with(LocalDensity.current) { ITEM_HEIGHT.toPx() }
  val from = networks.indexOfFirst { it.id == reorder.id }
  val density = LocalDensity.current
  // Half off the list to a side, or all of it past an end or out of sight.
  val outside by
    remember(from, networks.size, density) {
      derivedStateOf {
        with(density) {
          val top = from * itemPx + reorder.drag
          val seen = scroll.value - LIST_PADDING.toPx()
          abs(reorder.aside) > (NETWORK_NAV_WIDTH / 2).toPx() ||
            top <= maxOf(0f, seen) - itemPx ||
            top >= minOf(networks.size * itemPx, seen + scroll.viewportSize)
        }
      }
    }
  val to = if (from < 0 || outside) from else dragTarget(from, reorder.drag / itemPx, networks.size)
  val system = LocalViewConfiguration.current
  val quickHold =
    remember(system) {
      object : ViewConfiguration by system {
        override val longPressTimeoutMillis = HOLD_MS
      }
    }
  if (from >= 0) ScrollAtEdges(reorder, scroll, from, itemPx)
  Column(modifier.background(Colors.networkNav).verticalScroll(scroll).padding(top = LIST_PADDING)) {
    CompositionLocalProvider(LocalViewConfiguration provides quickHold) {
      networks.forEachIndexed { i, network ->
        key(network.id) {
          val slots =
            when {
              i == from || to < 0 -> 0
              i in (from + 1)..to -> -1
              i in to..<from -> 1
              else -> 0
            }
          NetworkItem(
            network,
            state.icons[network.id],
            network.id == state.selected,
            i,
            networks.size,
            slots * itemPx,
            reorder,
            nameDelay = system.longPressTimeoutMillis - HOLD_MS,
            onSelect = { onSelect(network.id) },
            onMove = onMove,
            onDrop = {
              if (!reorder.moved && !reorder.held) onSelect(network.id)
              else if (reorder.moved && to != from) onMove(from, to)
              reorder.reset()
            },
          )
        }
      }
    }
    val addNetwork = tr(R.string.layout_networkNav_addNetwork)
    Box(
      Modifier.fillMaxWidth()
        .height(46.dp)
        .semantics { contentDescription = addNetwork }
        .clickable(role = Role.Button, onClick = onAdd),
      Alignment.Center,
    ) {
      Icon(Icons.plus, Modifier.size(16.dp))
    }
  }
}

/** Scrolls the list under an item held at either end of it. */
@Composable
private fun ScrollAtEdges(reorder: Reorder, scroll: ScrollState, from: Int, itemPx: Float) {
  val padding = with(LocalDensity.current) { LIST_PADDING.toPx() }
  LaunchedEffect(reorder.id, from) {
    while (true) {
      withFrameNanos {}
      if (!reorder.moved) continue
      val top = padding + from * itemPx + reorder.drag - scroll.value
      val step =
        when {
          top < 0 -> -itemPx / 6
          top + itemPx > scroll.viewportSize -> itemPx / 6
          else -> continue
        }
      reorder.drag += scroll.scrollBy(step)
    }
  }
}

@Composable
private fun NetworkItem(
  network: JoinedNetwork,
  icon: Image?,
  active: Boolean,
  index: Int,
  count: Int,
  shift: Float,
  reorder: Reorder,
  nameDelay: Long,
  onSelect: () -> Unit,
  onMove: (Int, Int) -> Unit,
  onDrop: () -> Unit,
) {
  val dragged = reorder.id == network.id
  val animatedShift by animateFloatAsState(shift, tween(200))
  val scale by animateFloatAsState(if (dragged && reorder.moved) 1.5f else 1f, tween(200))
  val haptics = LocalHapticFeedback.current
  val slop = with(LocalDensity.current) { 6.dp.toPx() }
  val currentOnDrop by rememberUpdatedState(onDrop)
  LaunchedEffect(dragged) {
    if (!dragged) return@LaunchedEffect
    delay(nameDelay)
    if (!reorder.moved) haptics.performHapticFeedback(HapticFeedbackType.LongPress)
    reorder.held = true
  }
  val moveUp = tr(R.string.layout_networkNav_moveUp)
  val moveDown = tr(R.string.layout_networkNav_moveDown)
  Box(
    Modifier.fillMaxWidth()
      .height(ITEM_HEIGHT)
      .zIndex(if (dragged) 1f else 0f)
      .semantics {
        contentDescription = network.name
        selected = active
        customActions = buildList {
          if (index > 0)
            add(
              CustomAccessibilityAction(moveUp) {
                onMove(index, index - 1)
                true
              }
            )
          if (index < count - 1)
            add(
              CustomAccessibilityAction(moveDown) {
                onMove(index, index + 1)
                true
              }
            )
        }
      }
      .clickable(null, null, role = Role.Tab, onClick = onSelect)
      // Inside the click, which would otherwise take a long press's release.
      .pointerInput(network.id) {
        detectDragGesturesAfterLongPress(
          onDragStart = { reorder.reset(network.id) },
          onDragEnd = { currentOnDrop() },
          onDragCancel = { reorder.reset() },
        ) { change, amount ->
          change.consume()
          reorder.drag += amount.y
          reorder.aside += amount.x
          if (!reorder.moved && maxOf(abs(reorder.drag), abs(reorder.aside)) > slop) {
            if (!reorder.held) haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            reorder.moved = true
          }
        }
      },
    Alignment.Center,
  ) {
    if (active) {
      val right = LocalChatOnLeft.current
      Box(
        Modifier.align(if (right) Alignment.CenterEnd else Alignment.CenterStart)
          .offset(x = if (right) 4.dp else (-4).dp)
          .size(8.dp, 24.dp)
          .background(Colors.navIndicator, RoundedCornerShape(2.dp))
      )
    }
    Box(
      Modifier.graphicsLayer {
        // Off the drag the list is already in its new order.
        if (dragged) translationX = reorder.aside
        translationY = if (dragged) reorder.drag else if (reorder.id != null) animatedShift else 0f
        scaleX = scale
        scaleY = scale
      }
    ) {
      NetworkGem(network, icon, if (dragged && reorder.moved) Modifier.shadow(4.dp, CircleShape) else Modifier)
    }
    if (dragged && reorder.held && !reorder.moved) Tooltip(network.name)
  }
}

private val grayscale = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) })

/** A network's icon or its name's first letter, gray while it has no peers, and their number. */
@Composable
fun NetworkGem(network: JoinedNetwork, icon: Image?, modifier: Modifier = Modifier) =
  Box {
    val alone = network.peerCount == 0
    Box(modifier.size(40.dp).clip(CircleShape), Alignment.Center) {
      if (icon != null) {
        val data = remember(icon) { icon.data_.toByteArray() }
        AsyncImage(
          data,
          null,
          Modifier.fillMaxSize(),
          contentScale = ContentScale.Fit,
          colorFilter = if (alone) grayscale else null,
        )
      } else {
        Box(Modifier.fillMaxSize().background(if (alone) Colors.networkAlone else Colors.networkGem))
        Text(network.name.take(1), color = Color.White)
      }
    }
    val peers = NumberFormat.getInstance().format(minOf(network.peerCount, MAX_PEERS))
    Box(
      Modifier.align(Alignment.BottomEnd)
        .offset(4.8.dp, 4.8.dp)
        .height(16.dp)
        .widthIn(min = 16.dp)
        .shadow(1.dp, CircleShape)
        .background(Colors.networkPeers, CircleShape)
        .padding(horizontal = 3.2.dp),
      Alignment.Center,
    ) {
      Text(if (network.peerCount > MAX_PEERS) "$peers+" else peers, size = 9.6.sp)
    }
  }

private val arrow = GenericShape { size, _ ->
  moveTo(size.width, 0f)
  lineTo(size.width, size.height)
  lineTo(0f, size.height / 2)
}

@Composable
private fun Tooltip(label: String) {
  val right = LocalChatOnLeft.current
  val x = with(LocalDensity.current) { (NETWORK_NAV_WIDTH + 4.dp).roundToPx() }
  Popup(
    if (right) Alignment.CenterEnd else Alignment.CenterStart,
    IntOffset(if (right) -x else x, 0),
  ) {
    Row(verticalAlignment = Alignment.CenterVertically) {
      if (!right) Box(Modifier.size(6.dp, 12.dp).background(Colors.networkTooltip, arrow))
      Box(
        Modifier.height(32.dp)
          .background(Colors.networkTooltip, RoundedCornerShape(4.dp))
          .padding(horizontal = 10.dp),
        Alignment.Center,
      ) {
        Text(label, maxLines = 1)
      }
      if (right) Box(Modifier.size(6.dp, 12.dp).scale(-1f, 1f).background(Colors.networkTooltip, arrow))
    }
  }
}
