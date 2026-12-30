// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.content.pm.ActivityInfo
import android.view.KeyEvent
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
import androidx.compose.foundation.layout.exclude
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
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
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.Player
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.chat.LocalOutsideTouches
import gg.strims.app.ui.chat.OutsideTouches
import gg.strims.app.ui.chat.outsideChat
import gg.strims.network.v1.directory.Network

private val FOOTER_SIZE = 48.dp
private val CHAT_WIDTH = 260.dp
private val WIDE_CHAT_WIDTH = 420.dp
private val WIDE_LAYOUT = 1200.dp
private const val LANDSCAPE_RATIO = 1.2f

/** From this ratio on, as with a phone's keyboard up in landscape, the video has no room for its details. */
private const val SHALLOW_RATIO = 3f

/**
 * The networks and the directory, [network]'s or with null every network's, and the drawer over
 * them that holds the player and chat. Streams opened by a link are listed in [embedNetwork].
 * With a hardware keyboard, alt+y calls [onSwapSides], alt+r hides the chat beside a video and
 * alt+c the video beside chat.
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
  onSwapSides: () -> Unit = {},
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
  // The video at the height of the screen, its details scrolled off below.
  var fullHeight by rememberSaveable { mutableStateOf(false) }
  var chatHidden by rememberSaveable { mutableStateOf(false) }
  var chatAlone by rememberSaveable { mutableStateOf(false) }
  val showVideo = hasVideo && !chatAlone
  val showChat = !showVideo || !chatHidden
  val underPanel = fullscreen || embedFullscreen.showing || searching || settingsOpen
  SideEffect { drawer.covered = underPanel || !showChat }
  BackHandler(network != null, onHome)
  BackHandler(drawer.open && !fullscreen) { drawer.open = false }
  BackHandler(searching) { searching = false }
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
        onClose()
      },
    )
  // One player, moved between its places so its surface isn't rebuilt.
  val currentState by rememberUpdatedState(state)
  val currentActions by rememberUpdatedState(actions)
  val currentFullscreen by rememberUpdatedState(fullscreen)
  val heldControls = remember { mutableStateOf(false) }
  val video =
    remember(player) {
      movableContentOf<Modifier> { modifier ->
        val playing = currentState.source?.item?.listing?.embed
        if (playing == null) {
          VideoPlayer(player, currentState, currentFullscreen, currentActions, modifier, controlsVisible, playerMenu, heldControls)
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
  val outside = remember { OutsideTouches() }
  val movedChat =
    remember(drawer) {
      movableContentOf<Modifier> {
        CompositionLocalProvider(LocalOutsideTouches provides outside) { currentChat(drawer, it) }
      }
    }
  val placed: @Composable (Modifier) -> Unit = { if (hasVideo && !fullscreen) video(it) }

  val open = { item: DirectoryItem ->
    onOpen(item)
    drawer.reveal()
  }
  LaunchedEffect(drawer.reveals) {
    if (drawer.reveals == 0) return@LaunchedEffect
    fullscreen = false
    searching = false
    settingsOpen = false
    fullHeight = false
    chatAlone = false
  }

  val shown =
    remember(listings, network) { if (network == null) listings else listings.filter { it.network.id == network } }
  // Out of sight it loads no new pictures.
  val kept = kept(shown, (drawer.open && !drawer.dragging) || searching || settingsOpen)
  val directory = @Composable {
    Row(Modifier.fillMaxSize()) {
      val networks = @Composable { nav(Modifier.fillMaxHeight().width(NETWORK_NAV_WIDTH)) }
      if (!chatOnLeft) networks()
      Directory(kept, open, Modifier.weight(1f))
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

  val shortcuts = { event: KeyEvent ->
    // On many layouts the right alt key types letters of its own.
    val types = event.metaState and KeyEvent.META_ALT_RIGHT_ON != 0 && event.unicodeChar != 0
    val pressed = event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0
    if (!pressed || !event.isAltPressed || event.isCtrlPressed || event.isShiftPressed || event.isMetaPressed || types) {
      false
    } else {
      when (event.keyCode) {
        KeyEvent.KEYCODE_Y -> onSwapSides()
        KeyEvent.KEYCODE_R -> chatHidden = !chatHidden
        KeyEvent.KEYCODE_C -> {
          chatAlone = !chatAlone
          if (chatAlone) {
            fullscreen = false
            drawer.open = true
          }
        }
      }
      event.keyCode in SHORTCUTS
    }
  }
  UnhandledKeys(shortcuts)
  val focus = LocalFocusManager.current
  LaunchedEffect(showChat) { if (!showChat) focus.clearFocus() }

  val safe = WindowInsets.systemBars.union(WindowInsets.displayCutout)
  Box(
    Modifier.fillMaxSize()
      .background(if (drawer.shown) Color.Black else Colors.layoutFooter)
      .releasesControls(heldControls)
      .onPreviewKeyEvent { shortcuts(it.nativeKeyEvent) }
  ) {
    BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(safe).clipToBounds()) {
      val width = maxWidth
      val height = maxHeight
      Box(Modifier.fillMaxSize().silent(underPanel)) {
        if (width / height >= LANDSCAPE_RATIO) {
          val beside = if (chatOnLeft) PaddingValues(end = FOOTER_SIZE) else PaddingValues(start = FOOTER_SIZE)
          Box(Modifier.fillMaxSize().padding(beside).silent(drawer.shown)) { directory() }
          Footer(
            vertical = true,
            onHome,
            { searching = true },
            { settingsOpen = true },
            Modifier.align(if (chatOnLeft) Alignment.CenterEnd else Alignment.CenterStart)
              .fillMaxHeight()
              .width(FOOTER_SIZE)
              .silent(drawer.shown),
          )
          val keyboard = WindowInsets.ime.exclude(safe)
          Drawer(drawer) {
            val room: Density.() -> Dp = { height - keyboard.getBottom(this).toDp() }
            val density = LocalDensity.current
            // Derived, as the keyboard slides in and out over many frames.
            val shallow by
              remember(width, height, keyboard, density) {
                derivedStateOf { width / density.room() >= SHALLOW_RATIO }
              }
            Row(Modifier.fillMaxSize().imePadding()) {
              val chatWidth = if (shallow || width >= WIDE_LAYOUT) WIDE_CHAT_WIDTH else CHAT_WIDTH
              val chatModifier =
                when {
                  !showChat -> Modifier.aside().width(chatWidth)
                  showVideo -> Modifier.width(chatWidth)
                  else -> Modifier.weight(1f)
                }
              if (chatOnLeft) movedChat(chatModifier)
              if (hasVideo) {
                Stage(
                  current?.takeIf { it.item.snippet != null && !shallow },
                  state.aspectRatio,
                  if (embed != null) EMBED_BAR_HEIGHT else 0.dp,
                  room,
                  fullHeight,
                  onToggleHeight = { fullHeight = !fullHeight },
                  // Aside at its size beside chat: a larger one would ask for a better rendition.
                  if (showVideo) Modifier.weight(1f).outsideChat(outside)
                  else Modifier.aside().width((width - chatWidth).coerceAtLeast(0.dp)),
                  placed,
                )
              }
              if (!chatOnLeft) movedChat(chatModifier)
            }
          }
        } else {
          val videoHeight =
            minOf(width / state.aspectRatio, height * 0.4f) + if (embed != null) EMBED_BAR_HEIGHT else 0.dp
          Box(Modifier.fillMaxSize().padding(bottom = FOOTER_SIZE).silent(drawer.shown)) { directory() }
          Drawer(drawer) {
            Column(Modifier.fillMaxSize()) {
              if (hasVideo) {
                val size =
                  when {
                    !showVideo -> Modifier.aside().height(videoHeight)
                    showChat -> Modifier.height(videoHeight)
                    else -> Modifier.weight(1f)
                  }
                Box(size.fillMaxWidth().background(Color.Black).outsideChat(outside)) { placed(Modifier.fillMaxSize()) }
              }
              movedChat(if (showChat) Modifier.weight(1f) else Modifier.aside())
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
      }
      Search(
        searching,
        listings,
        embedNetwork,
        open,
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
  modifier: Modifier,
) {
  val peek = DRAWER_PEEK + 10.dp
  val beside = if (LocalChatOnLeft.current) PaddingValues(start = peek) else PaddingValues(end = peek)
  Box(modifier.fillMaxHeight().background(Colors.layoutBody).padding(beside)) {
    DirectoryGrid(listings, onOpen)
  }
}

/** The video beside chat and, if the directory has them, its details under it or, at [full] height, off below. */
@Composable
private fun Stage(
  item: DirectoryItem?,
  aspectRatio: Float,
  barHeight: Dp,
  room: Density.() -> Dp,
  full: Boolean,
  onToggleHeight: () -> Unit,
  modifier: Modifier,
  video: @Composable (Modifier) -> Unit,
) =
  Column(modifier.fillMaxHeight().background(Colors.layoutPlayer).verticalScroll(rememberScrollState())) {
    // Sized as it's laid out: Compose fails when a BoxWithConstraints around the moved video goes along with it.
    val size =
      Modifier.layout { measurable, constraints ->
        val width = constraints.maxWidth
        val most = if (item == null || full) room() else room() - VIDEO_META_HEIGHT
        val height = if (full) most else minOf(width.toDp() / aspectRatio + barHeight, most)
        val video = measurable.measure(Constraints.fixed(width, height.roundToPx().coerceAtLeast(0)))
        layout(video.width, video.height) { video.place(0, 0) }
      }
    video(size)
    if (item != null) VideoMeta(item.item, full, onToggleHeight)
  }

/** Keeps what is under something else, if [covered], from screen readers, which would read it all the same. */
private fun Modifier.silent(covered: Boolean) = if (covered) clearAndSetSemantics {} else this

/** Off the screen and taking no room, but still running. Views, such as an embed's, only follow what is placed. */
private fun Modifier.aside() = layout { measurable, constraints ->
  val placeable = measurable.measure(constraints)
  layout(0, 0) { placeable.place(2 * constraints.maxWidth, 0) }
}

/** [value], or while [hold] what it was before. */
@Composable
private fun <T> kept(value: T, hold: Boolean): T {
  var last by remember { mutableStateOf(value) }
  if (!hold) last = value
  return last
}

private val SHORTCUTS = setOf(KeyEvent.KEYCODE_Y, KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_C)

/** Offers [handle] the keys nothing in the window took, as when nothing has the focus. */
@Composable
private fun UnhandledKeys(handle: (KeyEvent) -> Boolean) {
  val view = LocalView.current
  val currentHandle by rememberUpdatedState(handle)
  DisposableEffect(view) {
    val listener = ViewCompat.OnUnhandledKeyEventListenerCompat { _, event -> currentHandle(event) }
    ViewCompat.addOnUnhandledKeyEventListener(view, listener)
    onDispose { ViewCompat.removeOnUnhandledKeyEventListener(view, listener) }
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
