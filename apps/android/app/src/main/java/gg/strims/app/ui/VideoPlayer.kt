// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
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
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.Player
import androidx.media3.common.text.Cue
import androidx.media3.ui.SubtitleView
import androidx.media3.ui.compose.PlayerSurface
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.player.CaptionKind
import gg.strims.app.player.CastDevice
import gg.strims.app.player.PlayerState
import kotlinx.coroutines.delay

private const val CONTROLS_IDLE_MS = 3_000L

/** What the controls do to the stream itself. */
interface StreamActions {
  fun cycleCaptions() {}

  fun pickQuality(id: String?) {}

  fun searchDevices(active: Boolean) {}

  fun cast(device: CastDevice?) {}

  fun stopCasting() {}

  /** Tries a stream that failed again. */
  fun retry() {}

  fun setViewport(width: Int, height: Int) {}
}

/** The menus the controls open. */
enum class PlayerMenu {
  Quality,
  Devices,
}

class PlayerActions(
  val togglePlaying: () -> Unit,
  val toggleMuted: () -> Unit,
  val stream: StreamActions,
  val toggleFullscreen: () -> Unit,
  val close: () -> Unit,
)

/** Has a touch anywhere on it let go of the player's controls that [held] keeps up. */
fun Modifier.releasesControls(held: MutableState<Boolean>) =
  pointerInput(held) {
    awaitEachGesture {
      awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
      held.value = false
    }
  }

/**
 * A stream's video and its controls, which show for a few seconds as it opens and at a touch. One of the controls
 * themselves keeps them up, by [held], until one elsewhere.
 */
@Composable
fun VideoPlayer(
  player: Player?,
  state: PlayerState,
  fullscreen: Boolean,
  actions: PlayerActions,
  modifier: Modifier = Modifier,
  controlsVisible: Boolean = false,
  initialMenu: PlayerMenu? = null,
  held: MutableState<Boolean> = remember { mutableStateOf(false) },
) {
  var menu by remember { mutableStateOf(initialMenu) }
  var touches by remember { mutableIntStateOf(0) }
  var visible by remember { mutableStateOf(false) }
  LaunchedEffect(state.source) { held.value = false }
  LaunchedEffect(touches, held.value, state.source) {
    if (touches == 0 && state.source == null) return@LaunchedEffect
    visible = true
    if (held.value) return@LaunchedEffect
    delay(CONTROLS_IDLE_MS)
    visible = false
  }

  val castable = (state.cast.devices.isNotEmpty() || state.cast.device != null) && !state.castConnecting
  BackHandler(menu != null) { menu = null }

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
      .onSizeChanged { actions.stream.setViewport(it.width, it.height) }
      .describedAs(R.string.player_video)
      .pointerInput(Unit) {
        detectTapGestures(
          onDoubleTap = { toggleFullscreen() },
          onPress = {
            held.value = false
            touches++
            menu = null
          },
        )
      },
    Alignment.Center,
  ) {
    if (player != null) PlayerSurface(player, Modifier.aspectRatio(state.aspectRatio))
    val shown = visible || controlsVisible || menu != null
    if (state.cues.isNotEmpty()) Captions(state.cues, raised = shown)
    if (state.casting) Casting(state.cast.device.orEmpty(), actions.stream::stopCasting)
    else if (state.failure != null) {
      val above = Modifier.padding(bottom = 50.dp)
      if (state.unplayableFormat) Unplayable(state.failure, above, what = Phrase(R.string.player_unplayableFormat))
      else Unplayable(state.failure, above, actions.stream::retry)
    }
    else if (!state.playing && !state.paused && !state.ended) Spinner()
    if (state.castError != null) CastError(state.castError, Modifier.align(Alignment.TopCenter))

    AnimatedVisibility(
      shown,
      Modifier.align(Alignment.BottomCenter),
      fadeIn(tween(400)),
      fadeOut(tween(400)),
    ) {
      val hold = {
        held.value = true
        touches++
      }
      Row(
        Modifier.fillMaxWidth()
          .height(50.dp)
          .background(Color.Black.copy(alpha = 0.2f))
          .pointerInput(Unit) { detectTapGestures(onPress = { hold() }) }
      ) {
        fun act(action: () -> Unit) = {
          hold()
          action()
        }
        if (state.paused) Control(tr(R.string.player_play), Icons.play, act(actions.togglePlaying))
        else Control(tr(R.string.player_pause), Icons.pause, act(actions.togglePlaying))
        if (state.muted) Control(tr(R.string.player_unmute), Icons.volumeOff, act(actions.toggleMuted))
        else Control(tr(R.string.player_mute), Icons.volumeUp, act(actions.toggleMuted))
        Spacer(Modifier.weight(1f))
        if (state.captionKinds.isNotEmpty()) {
          val label =
            when (state.captions) {
              null -> R.string.player_captionsOff
              CaptionKind.Subtitles -> R.string.player_subtitles
              CaptionKind.Captions -> R.string.player_captions
            }
          val icon = if (state.captions == null) Icons.captionsOff else Icons.captions
          Control(tr(label), icon, act(actions.stream::cycleCaptions))
        }
        if (state.qualities.isNotEmpty()) {
          Control(
            tr(R.string.player_quality),
            Icons.highQuality,
            act { menu = PlayerMenu.Quality.takeIf { menu != it } },
          )
        }
        if (castable) {
          Control(
            tr(if (state.casting) R.string.player_stopCasting else R.string.player_cast),
            if (state.cast.device != null) Icons.castConnected else Icons.cast,
            act {
              when {
                state.casting -> actions.stream.stopCasting()
                state.cast.device != null -> actions.stream.cast(null)
                else -> menu = PlayerMenu.Devices.takeIf { menu != it }
              }
            },
          )
        }
        if (fullscreen) Control(tr(R.string.player_exitFullScreen), Icons.fullscreenExit, act(actions.toggleFullscreen))
        else Control(tr(R.string.player_fullScreen), Icons.fullscreen, act(actions.toggleFullscreen))
        Control(tr(R.string.player_close), Icons.close, actions.close)
      }
    }
    // Each over its button, which full screen and close follow.
    val end = if (menu == PlayerMenu.Quality && castable) 150.dp else 100.dp
    val above = Modifier.align(Alignment.BottomEnd).padding(start = 8.dp, top = 8.dp, end = end, bottom = 50.dp)
    when (menu) {
      PlayerMenu.Quality ->
        Menu(above) {
          val pick = { id: String? ->
            actions.stream.pickQuality(id)
            menu = null
          }
          val playing = state.qualities.find { it.id == state.quality }
          val auto =
            if (state.pickedQuality == null && playing != null)
              tr(R.string.player_autoPlaying, "rendition" to playing.label)
            else tr(R.string.player_auto)
          Choice(auto, state.pickedQuality == null) { pick(null) }
          for (r in state.qualities) Choice(r.label, state.pickedQuality == r.id) { pick(r.id) }
        }
      PlayerMenu.Devices -> {
        DisposableEffect(Unit) {
          actions.stream.searchDevices(true)
          onDispose { actions.stream.searchDevices(false) }
        }
        Menu(above) {
          for (device in state.cast.devices) {
            Choice(device.name, null) {
              actions.stream.cast(device)
              menu = null
            }
          }
        }
      }
      null -> {}
    }
  }
}

/** The menu of the web's quality button. */
@Composable
private fun Menu(modifier: Modifier, content: @Composable () -> Unit) =
  Column(
    modifier
      .background(Color.Black.copy(alpha = 0.85f), RoundedCornerShape(4.dp))
      .width(IntrinsicSize.Max)
      .widthIn(min = 160.dp)
      .verticalScroll(rememberScrollState())
      .padding(vertical = 4.dp)
  ) {
    content()
  }

/** An entry, with a mark if it's [chosen]; null for a menu of actions. */
@Composable
private fun Choice(label: String, chosen: Boolean?, onClick: () -> Unit) {
  val click =
    if (chosen == null) Modifier.clickable(role = Role.Button, onClick = onClick)
    else Modifier.selectable(chosen, role = Role.RadioButton, onClick = onClick)
  Row(
    click.fillMaxWidth().heightIn(min = 30.dp).padding(horizontal = 12.dp),
    Arrangement.spacedBy(8.dp),
    Alignment.CenterVertically,
  ) {
    if (chosen == true) Icon(Icons.done, Modifier.size(16.dp), Color.White)
    else if (chosen == false) Spacer(Modifier.size(16.dp))
    Text(label, size = 13.sp, color = Color.White, maxLines = 1)
  }
}

/** The cues showing, styled as the system's caption settings say, and [raised] over the controls. */
@Composable
private fun Captions(cues: List<Cue>, raised: Boolean) =
  BoxWithConstraints(Modifier.fillMaxSize()) {
    val controls = if (raised) 50.dp / maxHeight else 0f
    AndroidView(
      {
        SubtitleView(it).apply {
          setUserDefaultStyle()
          setUserDefaultTextSize()
        }
      },
      Modifier.fillMaxSize(),
      update = {
        it.setBottomPaddingFraction(maxOf(controls + 0.02f, SubtitleView.DEFAULT_BOTTOM_PADDING_FRACTION))
        it.setCues(cues)
      },
    )
  }

@Composable
private fun Casting(device: String, onStop: () -> Unit) =
  Column(
    Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.85f)),
    Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
    Alignment.CenterHorizontally,
  ) {
    Icon(Icons.castConnected, Modifier.size(48.dp), Color.White)
    Text(tr(R.string.player_castingTo, "device" to device), color = Color.White)
    Text(
      tr(R.string.player_stopCasting),
      Modifier.border(1.dp, Color.White.copy(alpha = 0.6f), RoundedCornerShape(4.dp))
        .clickable(role = Role.Button, onClick = onStop)
        .padding(horizontal = 14.dp, vertical = 6.dp),
      color = Color.White,
    )
  }

@Composable
private fun CastError(error: Phrase, modifier: Modifier) =
  Text(
    tr(error),
    modifier
      .padding(horizontal = 16.dp, vertical = 12.dp)
      .background(Color.Black.copy(alpha = 0.8f), RoundedCornerShape(4.dp))
      .padding(horizontal = 12.dp, vertical = 6.dp),
    13.sp,
    Color.White,
  )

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
  Icon(Icons.loop, Modifier.size(144.dp).rotate(angle), Colors.text.copy(alpha = 0.8f))
}

@Composable
internal fun Unplayable(
  detail: Phrase,
  modifier: Modifier = Modifier,
  onRetry: (() -> Unit)? = null,
  what: Phrase = Phrase(R.string.player_unplayable),
) =
  Column(
    modifier.fillMaxSize().padding(horizontal = 16.dp),
    Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    Alignment.CenterHorizontally,
  ) {
    // The logo, on its side.
    val alpha by
      rememberInfiniteTransition()
        .animateFloat(0.9f, 0.8f, infiniteRepeatable(tween(1000, easing = LinearEasing), RepeatMode.Reverse))
    Canvas(Modifier.size(64.dp).rotate(-90f).graphicsLayer { this.alpha = alpha }) {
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
    Text(tr(what), color = Color.White)
    Text(tr(detail), Modifier.widthIn(max = 480.dp), 12.8.sp, Color.White.copy(alpha = 0.7f), maxLines = 3)
    if (onRetry != null) PrimaryButton(tr(R.string.common_tryAgain), onRetry)
  }
