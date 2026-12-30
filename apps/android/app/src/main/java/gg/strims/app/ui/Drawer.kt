// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import gg.strims.app.R
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

/** How much of the closed drawer shows. */
val DRAWER_PEEK = 50.dp

private const val DRAG_THRESHOLD = 200f
private const val SWIPE_VELOCITY = 500f
private const val SWIPE_DISTANCE = 50f

/**
 * How much of a drawer [width] wide shows, dragged [drag] from rest: negative
 * toward open, positive toward closed.
 */
internal fun drawerReveal(open: Boolean, drag: Float, width: Float, peek: Float): Float =
  if (open) width - drag.coerceIn(0f, (width - peek).coerceAtLeast(0f)) else (-drag).coerceIn(minOf(peek, width), width)

/** Whether a drawer let go at [drag] dp, moving at [velocity] dp/s, ends open. */
internal fun drawerSettlesOpen(open: Boolean, drag: Float, velocity: Float): Boolean =
  if (open) drag <= if (velocity >= SWIPE_VELOCITY) SWIPE_DISTANCE else DRAG_THRESHOLD
  else drag < if (velocity <= -SWIPE_VELOCITY) -SWIPE_DISTANCE else -DRAG_THRESHOLD

@Stable
class DrawerState(open: Boolean = false) {
  var open by mutableStateOf(open)

  /** Whether something lies over it, such as a full screen video. */
  var covered by mutableStateOf(false)
    internal set

  /** Open, or being pulled open. */
  var shown by mutableStateOf(open)
    internal set

  internal var dragging by mutableStateOf(false)

  internal var reveals by mutableIntStateOf(0)
    private set

  /** Opens it on the stream just opened, closing what lies over it. */
  fun reveal() {
    open = true
    reveals++
  }
}

@Composable
fun rememberDrawerState(): DrawerState =
  rememberSaveable(saver = Saver({ it.open }, { DrawerState(it) })) { DrawerState() }

/** Whether the chat drawer is on the left, and with it the networks on the right. */
val LocalChatOnLeft = staticCompositionLocalOf { false }

/** A panel as wide as its parent, pulled in from the right edge, or with [LocalChatOnLeft] the left. */
@Composable
fun Drawer(state: DrawerState, content: @Composable () -> Unit) {
  val outward = if (LocalChatOnLeft.current) -1 else 1
  val density = LocalDensity.current
  val scope = rememberCoroutineScope()
  val peek = with(density) { DRAWER_PEEK.toPx() }
  var width by remember { mutableFloatStateOf(0f) }
  var drag by remember { mutableFloatStateOf(0f) }
  val reveal = remember { Animatable(-1f) }

  LaunchedEffect(state.open, width) {
    state.shown = state.open
    if (width == 0f) return@LaunchedEffect
    val target = drawerReveal(state.open, 0f, width, peek)
    if (reveal.value < 0 || reveal.value > width) reveal.snapTo(target)
    else reveal.animateTo(target, tween(200, easing = easeInOut))
  }

  // Drags are read by nodes that stay put: the moving panel would see the
  // finger's position less its own.
  val drags =
    Modifier.draggable(
      rememberDraggableState {
        drag += it * outward
        state.shown = state.open || with(density) { drag.toDp() } < (-10).dp
        scope.launch { if (state.dragging) reveal.snapTo(drawerReveal(state.open, drag, width, peek)) }
      },
      Orientation.Horizontal,
      onDragStarted = {
        drag = 0f
        state.dragging = true
      },
      onDragStopped = { velocity ->
        state.dragging = false
        val open =
          with(density) { drawerSettlesOpen(state.open, drag.toDp().value, velocity.toDp().value * outward) }
        if (open != state.open) {
          state.open = open
        } else {
          state.shown = open
          scope.launch {
            reveal.animateTo(drawerReveal(open, 0f, width, peek), tween(200, easing = easeInOut))
          }
        }
      },
    )

  Box(
    Modifier.fillMaxSize()
      .onSizeChanged { width = it.width.toFloat() }
      .then(if (state.open) drags else Modifier)
  ) {
    Box(
      Modifier.fillMaxSize()
        .offset { IntOffset(outward * (width - reveal.value.coerceAtLeast(0f)).roundToInt(), 0) }
        .shadow(8.dp)
        .background(Colors.layoutChat)
    ) {
      content()
    }
    if (!state.open) {
      // Closed, the peek only opens the drawer. The system's back gesture
      // starts at the same edge, so a tap opens it too.
      Box(
        Modifier.align(if (outward < 0) Alignment.CenterStart else Alignment.CenterEnd)
          .fillMaxHeight()
          .width(DRAWER_PEEK)
          .systemGestureExclusion()
          .describedAs(R.string.player_openPlayer)
          .then(drags)
          .clickable(remember { MutableInteractionSource() }, null) { state.open = true }
      )
    }
  }
}

private val easeInOut = CubicBezierEasing(0.42f, 0f, 0.58f, 1f)
