// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.Player
import androidx.media3.ui.compose.PlayerSurface
import gg.strims.app.R
import gg.strims.app.player.PlayerState
import kotlinx.coroutines.delay

private const val CONTROLS_IDLE_MS = 3_000L

class PlayerActions(
  val togglePlaying: () -> Unit,
  val toggleMuted: () -> Unit,
  val toggleFullscreen: () -> Unit,
  val close: () -> Unit,
)

/** A stream's video and its controls, which a touch shows for a few seconds. */
@Composable
fun VideoPlayer(
  player: Player?,
  state: PlayerState,
  fullscreen: Boolean,
  actions: PlayerActions,
  modifier: Modifier = Modifier,
  controlsVisible: Boolean = false,
) {
  var touches by remember { mutableIntStateOf(0) }
  var visible by remember { mutableStateOf(false) }
  LaunchedEffect(touches) {
    if (touches == 0) return@LaunchedEffect
    visible = true
    delay(CONTROLS_IDLE_MS)
    visible = false
  }

  val view = LocalView.current
  DisposableEffect(state.playing) {
    view.keepScreenOn = state.playing
    onDispose { view.keepScreenOn = false }
  }

  val toggleFullscreen by rememberUpdatedState(actions.toggleFullscreen)
  Box(
    modifier
      .background(Color.Black)
      .clipToBounds()
      .semantics { contentDescription = "Video" }
      .pointerInput(Unit) {
        detectTapGestures(onDoubleTap = { toggleFullscreen() }, onPress = { touches++ })
      },
    Alignment.Center,
  ) {
    if (player != null) PlayerSurface(player, Modifier.aspectRatio(state.aspectRatio))
    if (state.failure != null) Unplayable(state.failure, Modifier.padding(bottom = 50.dp))
    else if (!state.playing && !state.paused) Spinner()

    AnimatedVisibility(
      visible || controlsVisible,
      Modifier.align(Alignment.BottomCenter),
      fadeIn(tween(400)),
      fadeOut(tween(400)),
    ) {
      Row(Modifier.fillMaxWidth().height(50.dp).background(Color.Black.copy(alpha = 0.2f))) {
        fun act(action: () -> Unit) = {
          touches++
          action()
        }
        if (state.paused) Control(tr(R.string.player_play), Icons.play, act(actions.togglePlaying))
        else Control(tr(R.string.player_pause), Icons.pause, act(actions.togglePlaying))
        if (state.muted) Control(tr(R.string.player_unmute), Icons.volumeOff, act(actions.toggleMuted))
        else Control(tr(R.string.player_mute), Icons.volumeUp, act(actions.toggleMuted))
        Spacer(Modifier.weight(1f))
        if (fullscreen) Control(tr(R.string.player_exitFullScreen), Icons.fullscreenExit, act(actions.toggleFullscreen))
        else Control(tr(R.string.player_fullScreen), Icons.fullscreen, act(actions.toggleFullscreen))
        Control(tr(R.string.player_close), Icons.close, actions.close)
      }
    }
  }
}

@Composable
private fun Control(label: String, icon: ImageVector, onClick: () -> Unit) =
  Box(
    Modifier.semantics { contentDescription = label }
      .clickable(role = Role.Button, onClick = onClick)
      .padding(10.dp)
  ) {
    Icon(icon, Modifier.size(30.dp), Color.White)
  }

@Composable
private fun Spinner() {
  val angle by
    rememberInfiniteTransition().animateFloat(0f, 360f, infiniteRepeatable(tween(2000, easing = LinearEasing)))
  Icon(Icons.loop, Modifier.size(24.dp).rotate(angle), Colors.text.copy(alpha = 0.8f))
}

@Composable
internal fun Unplayable(detail: String, modifier: Modifier = Modifier, onRetry: (() -> Unit)? = null) =
  Column(
    modifier.fillMaxSize().padding(horizontal = 16.dp),
    Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    Alignment.CenterHorizontally,
  ) {
    // The logo, on its side.
    Canvas(Modifier.size(64.dp).rotate(-90f)) {
      val unit = size.width / 926
      val r = 139 * unit
      for ((x, y) in listOf(327 to 229, 732 to 463, 327 to 697)) {
        drawCircle(Colors.playerError, r, Offset(x * unit, y * unit))
      }
      val triangle = Path().apply {
        moveTo(854 * unit, 463 * unit)
        lineTo(269 * unit, 125 * unit)
        lineTo(269 * unit, 801 * unit)
        close()
      }
      drawPath(triangle, Colors.playerError)
      val hole = Path().apply {
        moveTo(640 * unit, 463 * unit)
        lineTo(380 * unit, 313 * unit)
        lineTo(380 * unit, 613 * unit)
        close()
      }
      drawPath(hole, Color.Black)
    }
    Text(tr(R.string.player_unplayable), color = Color.White)
    if (detail.isNotEmpty()) {
      Text(detail, Modifier.widthIn(max = 480.dp), 12.8.sp, Color.White.copy(alpha = 0.7f), maxLines = 3)
    }
    if (onRetry != null) PrimaryButton("Try again", onRetry)
  }
