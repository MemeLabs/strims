// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import gg.strims.app.R
import gg.strims.app.rpc.Frontend
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.Text
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.tr
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

private val NAV_WIDTH = 150.dp
private val NAV_PEEK = 10.dp

/** What the settings' pages share. Its [scope] outlives them, so leaving a page doesn't undo its save. */
@Stable
internal class Settings(val frontend: Frontend, val scope: CoroutineScope, initial: Page?) {
  var page by mutableStateOf(initial ?: Page.Profile)
    private set

  /** Counts the pages opened, as one may be opened again. */
  var visits by mutableIntStateOf(0)
    private set

  var navOpen by mutableStateOf(initial == null)

  fun open(page: Page) {
    if (page != this.page) visits++
    this.page = page
  }

  /** Goes on to [next], unless the reader has left the page opened as [visit]. */
  fun leave(visit: Int, next: Page) {
    if (visits == visit) open(next)
  }

  /** What a title bar's arrow does on [page], if it has one. */
  fun back(page: Page): (() -> Unit)? = page.parent?.let { { open(it) } }
}

/** The visit of [Settings.visits] a page is shown for. */
internal val LocalVisit = staticCompositionLocalOf { 0 }

/** Whether the chat drawer opens from the left. */
class ChatOnLeft(val value: Boolean, val onChange: (Boolean) -> Unit)

/** The settings over the whole screen while [open]. */
@Composable
fun SettingsOverlay(
  open: Boolean,
  frontend: Frontend?,
  scope: CoroutineScope,
  chatOnLeft: ChatOnLeft,
  onClose: () -> Unit,
  initialPage: Page? = null,
) =
  AnimatedVisibility(
    open && frontend != null,
    enter = slideInVertically(tween(200)) { it },
    exit = slideOutVertically(tween(200)) { it },
  ) {
    if (frontend == null) return@AnimatedVisibility
    val state = remember(frontend) { Settings(frontend, scope, initialPage) }
    val parent = state.page.parent
    BackHandler {
      when {
        state.navOpen -> onClose()
        parent != null -> state.open(parent)
        else -> state.navOpen = true
      }
    }
    Column(Modifier.fillMaxSize().background(Colors.layoutBody).pointerInput(Unit) {}.imePadding()) {
      Header({ state.navOpen = !state.navOpen }, onClose)
      BoxWithConstraints(Modifier.fillMaxSize().clipToBounds()) {
        CompositionLocalProvider(LocalWide provides (maxWidth >= 768.dp)) { Body(state, chatOnLeft) }
      }
    }
  }

/** The title, which pulled down closes the settings. */
@Composable
private fun Header(onMenu: () -> Unit, onClose: () -> Unit) {
  val threshold = with(LocalDensity.current) { 40.dp.toPx() }
  var drag by remember { mutableFloatStateOf(0f) }
  Row(
    Modifier.fillMaxWidth()
      .height(50.dp)
      .background(Colors.layoutFooter)
      .draggable(
        rememberDraggableState { drag += it },
        Orientation.Vertical,
        onDragStarted = { drag = 0f },
        onDragStopped = { if (drag > threshold) onClose() },
      ),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    HeaderButton(Icons.bars, tr(R.string.settings_menu), 22.dp, onMenu)
    Text(tr(R.string.layout_header_settings), Modifier.weight(1f).semantics { heading() })
    HeaderButton(Icons.closeDown, tr(R.string.settings_close), 25.6.dp, onClose)
  }
}

@Composable
private fun HeaderButton(icon: ImageVector, label: String, size: Dp, onClick: () -> Unit) =
  Box(
    Modifier.size(50.dp).semantics { contentDescription = label }.clickable(role = Role.Button, onClick = onClick),
    Alignment.Center,
  ) {
    Icon(icon, Modifier.size(size))
  }

/** The page, and the sections' links that slide over it from the left. */
@Composable
private fun Body(settings: Settings, chatOnLeft: ChatOnLeft) {
  val density = LocalDensity.current
  val scope = rememberCoroutineScope()
  val closed = with(density) { (NAV_PEEK - NAV_WIDTH).toPx() }
  val offset = remember { Animatable(if (settings.navOpen) 0f else closed) }
  LaunchedEffect(settings.navOpen) { offset.animateTo(if (settings.navOpen) 0f else closed, tween(200)) }
  val swipe = with(density) { 500.dp.toPx() }
  Box(
    Modifier.fillMaxSize()
      .draggable(
        rememberDraggableState { scope.launch { offset.snapTo((offset.value + it).coerceIn(closed, 0f)) } },
        Orientation.Horizontal,
        onDragStopped = { velocity ->
          val open = if (abs(velocity) > swipe) velocity > 0 else offset.value > closed / 2
          if (open == settings.navOpen) scope.launch { offset.animateTo(if (open) 0f else closed, tween(200)) }
          else settings.navOpen = open
        },
      )
  ) {
    Box(Modifier.fillMaxSize().padding(start = NAV_PEEK)) {
      key(settings.visits) {
        CompositionLocalProvider(LocalVisit provides remember { settings.visits }) { PageContent(settings, chatOnLeft) }
      }
    }
    if (settings.navOpen) {
      Box(
        Modifier.fillMaxSize().describedAs(R.string.settings_closeMenu).clickable(null, null) {
          settings.navOpen = false
        }
      )
    }
    val shown by remember { derivedStateOf { offset.value > closed } }
    Nav(settings, shown, Modifier.offset { IntOffset(offset.value.roundToInt(), 0) })
  }
}

@Composable
private fun Nav(settings: Settings, shown: Boolean, modifier: Modifier) {
  val ingress = loaded { settings.frontend.videoIngress.isSupported().supported }
  val egress = loaded { settings.frontend.hlsEgress.isSupported().supported }
  Column(
    modifier
      .width(NAV_WIDTH)
      .fillMaxHeight()
      .shadow(4.dp)
      .background(Colors.settingsNav)
      .verticalScroll(rememberScrollState())
  ) {
    // Closed, only the panel's edge is there.
    if (!shown) return@Column
    if (listOf(ingress, egress).any { it.value == null && it.error == null }) return@Column
    for (section in Section.entries) {
      if (section == Section.VideoIngress && ingress.value != true) continue
      if (section == Section.VideoEgress && egress.value != true) continue
      val active = settings.page.section == section
      Text(
        tr(section.title),
        Modifier.fillMaxWidth()
          .padding(4.dp)
          .background(if (active) Colors.settingsNavActive else Colors.settingsNav, RoundedCornerShape(4.dp))
          .semantics { selected = active }
          .clickable(role = Role.Tab) {
            settings.open(section.page)
            settings.navOpen = false
          }
          .padding(horizontal = 8.dp, vertical = 9.dp),
        maxLines = 1,
      )
    }
  }
}
