// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.content.pm.ActivityInfo
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.movableContentOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.Player
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.network.v1.directory.Network

private val FOOTER_SIZE = 48.dp
private val CHAT_WIDTH = 260.dp
private const val LANDSCAPE_RATIO = 1.2f

/**
 * The networks and the directory, [network]'s or with null every network's, and the drawer over
 * them that holds the player and chat. Streams opened by a link are listed in [embedNetwork].
 */
@Composable
fun MainLayout(
  listings: List<DirectoryItem>,
  player: Player?,
  state: PlayerState,
  onOpen: (DirectoryItem) -> Unit,
  onTogglePlaying: () -> Unit,
  onToggleMuted: () -> Unit,
  stream: StreamActions,
  onClose: () -> Unit,
  nav: @Composable (Modifier) -> Unit,
  network: Long?,
  onHome: () -> Unit,
  chat: @Composable (DrawerState, Modifier) -> Unit,
  drawer: DrawerState = rememberDrawerState(),
  embedNetwork: Network = Network(),
  controlsVisible: Boolean = false,
  playerMenu: PlayerMenu? = null,
  initialSearch: String? = null,
  settings: @Composable (open: Boolean, onClose: () -> Unit) -> Unit = { _, _ -> },
  initialSettings: Boolean = false,
) {
  val chatOnLeft = LocalChatOnLeft.current
  val hasVideo = state.source != null
  var fullscreen by rememberSaveable { mutableStateOf(false) }
  LaunchedEffect(hasVideo) { if (!hasVideo) fullscreen = false }
  val embed = state.source?.item?.listing?.embed
  val embedFullscreen = remember { EmbedFullscreen() }
  if (fullscreen || embedFullscreen.showing) Fullscreen(landscape = state.aspectRatio > 1)
  var searching by rememberSaveable { mutableStateOf(initialSearch != null) }
  var settingsOpen by rememberSaveable { mutableStateOf(initialSettings) }
  val covered = fullscreen || embedFullscreen.showing || searching || settingsOpen
  SideEffect { drawer.covered = covered }
  BackHandler(network != null, onHome)
  BackHandler(searching) { searching = false }
  BackHandler(drawer.open && !fullscreen) { drawer.open = false }
  BackHandler(fullscreen) { fullscreen = false }
  BackHandler(embedFullscreen.showing, embedFullscreen::exit)

  val actions =
    PlayerActions(
      togglePlaying = onTogglePlaying,
      toggleMuted = onToggleMuted,
      stream = stream,
      toggleFullscreen = { fullscreen = !fullscreen },
      close = {
        fullscreen = false
        drawer.open = false
        onClose()
      },
    )
  // One player, moved between its places so its surface isn't rebuilt.
  val currentState by rememberUpdatedState(state)
  val currentActions by rememberUpdatedState(actions)
  val currentFullscreen by rememberUpdatedState(fullscreen)
  val video =
    remember(player) {
      movableContentOf<Modifier> { modifier ->
        val playing = currentState.source?.item?.listing?.embed
        if (playing == null) {
          VideoPlayer(player, currentState, currentFullscreen, currentActions, modifier, controlsVisible, playerMenu)
        } else {
          EmbedPlayer(
            playing,
            embedFullscreen,
            expanded = currentFullscreen,
            onExpand = { currentActions.toggleFullscreen() },
            onClose = { currentActions.close() },
            modifier,
          )
        }
      }
    }
  // One chat too, which keeps its drafts and its place as the screen turns.
  val currentChat by rememberUpdatedState(chat)
  val movedChat = remember(drawer) { movableContentOf<Modifier> { currentChat(drawer, it) } }
  val placed: @Composable (Modifier) -> Unit = { if (hasVideo && !fullscreen) video(it) }

  val directory = @Composable {
    Row(Modifier.fillMaxSize()) {
      val networks = @Composable { nav(Modifier.fillMaxHeight().width(NETWORK_NAV_WIDTH)) }
      if (!chatOnLeft) networks()
      val shown = if (network == null) listings else listings.filter { it.network.id == network }
      Directory(shown, onOpen, drawer, Modifier.weight(1f))
      if (chatOnLeft) networks()
    }
  }

  // The listing as the directory has it now, else as it was opened.
  val source = state.source
  val current =
    listings.find {
      it.network.id == source?.network?.id &&
        (it.item.id == source.item.id || it.item.listing == source.item.listing)
    } ?: source

  Box(Modifier.fillMaxSize().background(if (drawer.shown) Color.Black else Colors.layoutFooter)) {
    BoxWithConstraints(
      Modifier.fillMaxSize()
        .windowInsetsPadding(WindowInsets.systemBars.union(WindowInsets.displayCutout))
        .clipToBounds()
    ) {
      if (maxWidth / maxHeight >= LANDSCAPE_RATIO) {
        val beside = if (chatOnLeft) PaddingValues(end = FOOTER_SIZE) else PaddingValues(start = FOOTER_SIZE)
        Box(Modifier.fillMaxSize().padding(beside)) { directory() }
        Footer(
          vertical = true,
          onHome,
          { searching = true },
          { settingsOpen = true },
          Modifier.align(if (chatOnLeft) Alignment.CenterEnd else Alignment.CenterStart)
            .fillMaxHeight()
            .width(FOOTER_SIZE),
        )
        Drawer(drawer) {
          Row(Modifier.fillMaxSize()) {
            if (hasVideo) Stage(current?.takeIf { it.item.snippet != null }, Modifier.weight(1f), placed)
            movedChat(if (hasVideo) Modifier.width(CHAT_WIDTH) else Modifier.weight(1f))
          }
        }
      } else {
        val videoHeight =
          minOf(maxWidth / state.aspectRatio, maxHeight * 0.4f) + if (embed != null) EMBED_BAR_HEIGHT else 0.dp
        Box(Modifier.fillMaxSize().padding(bottom = FOOTER_SIZE)) { directory() }
        Drawer(drawer) {
          Column(Modifier.fillMaxSize()) {
            if (hasVideo) {
              Box(Modifier.fillMaxWidth().background(Color.Black), Alignment.Center) {
                placed(Modifier.fillMaxWidth().height(videoHeight))
              }
            }
            movedChat(Modifier.weight(1f))
          }
        }
        val y by animateDpAsState(if (drawer.shown) 60.dp else 0.dp, tween(200, easing = LinearEasing))
        Box(Modifier.fillMaxSize()) {
          if (y < 60.dp) {
            Footer(
              vertical = false,
              onHome,
              { searching = true },
              { settingsOpen = true },
              Modifier.align(Alignment.BottomCenter).offset(y = y).fillMaxWidth().height(FOOTER_SIZE),
            )
          }
        }
      }
      Search(
        searching,
        listings,
        embedNetwork,
        onOpen = {
          searching = false
          onOpen(it)
          drawer.open = true
        },
        onClose = { searching = false },
        initialSearch.orEmpty(),
      )
      settings(settingsOpen) { settingsOpen = false }
    }
    if (hasVideo && fullscreen) video(Modifier.fillMaxSize())
  }
}

@Composable
private fun Directory(
  listings: List<DirectoryItem>,
  onOpen: (DirectoryItem) -> Unit,
  drawer: DrawerState,
  modifier: Modifier,
) {
  val peek = DRAWER_PEEK + 10.dp
  val beside = if (LocalChatOnLeft.current) PaddingValues(start = peek) else PaddingValues(end = peek)
  Box(modifier.fillMaxHeight().background(Colors.layoutBody).padding(beside)) {
    DirectoryGrid(listings) {
      onOpen(it)
      drawer.open = true
    }
  }
}

/** The video beside chat, over its details if the directory has them or, at full height, hiding them below. */
@Composable
private fun Stage(item: DirectoryItem?, modifier: Modifier, video: @Composable (Modifier) -> Unit) {
  var full by rememberSaveable { mutableStateOf(false) }
  BoxWithConstraints(modifier.fillMaxHeight().background(Color.Black)) {
    val height = if (full || item == null) maxHeight else (maxHeight - VIDEO_META_HEIGHT).coerceAtLeast(0.dp)
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
      video(Modifier.fillMaxWidth().height(height))
      if (item != null) VideoMeta(item.item) { full = !full }
    }
  }
}

/** Hides the system bars, and turns the screen on its side for a wide video. */
@Composable
private fun Fullscreen(landscape: Boolean) {
  val activity = LocalActivity.current ?: return
  DisposableEffect(landscape) {
    val bars = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
    bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    bars.hide(WindowInsetsCompat.Type.systemBars())
    if (landscape) activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    onDispose {
      bars.show(WindowInsetsCompat.Type.systemBars())
      activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    }
  }
}
