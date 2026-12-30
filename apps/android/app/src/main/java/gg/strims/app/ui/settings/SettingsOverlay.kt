// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationVector1D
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
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.SaverScope
import androidx.compose.runtime.saveable.rememberSaveable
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
import androidx.compose.ui.unit.Density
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
import java.io.ByteArrayOutputStream
import java.io.ObjectInputStream
import java.io.ObjectOutputStream
import java.io.Serializable
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

private val NAV_WIDTH = 150.dp
private val NAV_PEEK = 10.dp
private val SWIPE = 50.dp

/** The least a second a swipe goes when let go. */
private val SWIPE_VELOCITY = 500.dp

/** What the settings' pages share. Its [scope] outlives them, so leaving a page doesn't undo its save. */
@Stable
internal class Settings(val frontend: Frontend, val scope: CoroutineScope, initial: Page?) {
  var page by mutableStateOf(initial ?: Page.Profile)
    private set

  /** Counts the pages opened, as one may be opened again. */
  var visits by mutableIntStateOf(0)
    private set

  /** The pages that led to this one from the sections' list, which is under the first. */
  private val trail = generateSequence(initial?.parent) { it.parent }.toMutableList().apply { reverse() }

  /** Whether the sections' list is where the reader is, and not only open over a page. */
  private var atList = initial == null
  private var navShown by mutableStateOf(initial == null)

  var navOpen: Boolean
    get() = navShown
    set(open) {
      navShown = open
      atList = false
    }

  fun open(page: Page) {
    if (page == this.page) return
    trail += this.page
    show(page)
  }

  /** Opens a section from the list. */
  fun pick(section: Section) {
    if (atList) {
      trail.clear()
      show(section.page)
    } else {
      open(section.page)
    }
    navOpen = false
  }

  /** Goes on to [next], unless the reader has left the page opened as [visit]. */
  fun leave(visit: Int, next: Page) {
    if (visits == visit) replace(next)
  }

  /** What a title bar's arrow does on [page], if it has one. */
  fun back(page: Page): (() -> Unit)? = page.parent?.let { { replace(it) } }

  /** Goes to where the reader came from; false if that's out of the settings. */
  fun goBack(): Boolean {
    when {
      atList -> return false
      navOpen -> navOpen = false
      trail.isNotEmpty() -> show(trail.removeAt(trail.lastIndex))
      else -> {
        navShown = true
        atList = true
      }
    }
    return true
  }

  /** Puts [next] in this page's place, or returns to it if it led here. */
  private fun replace(next: Page) {
    val i = trail.lastIndexOf(next)
    if (i >= 0) trail.subList(i, trail.size).clear()
    show(next)
  }

  private fun show(page: Page) {
    if (page != this.page) visits++
    this.page = page
  }

  /** The pages, and nothing typed in them. */
  private class Place(val trail: List<Page>, val page: Page, val atList: Boolean, val navShown: Boolean) : Serializable

  /** Keeps the reader's place for when the system makes the window anew. */
  class Saver(private val frontend: Frontend, private val scope: CoroutineScope) :
    androidx.compose.runtime.saveable.Saver<Settings, ByteArray> {
    override fun SaverScope.save(value: Settings): ByteArray {
      val place = value.run { Place(ArrayList(trail), page, atList, navShown) }
      return ByteArrayOutputStream().also { ObjectOutputStream(it).writeObject(place) }.toByteArray()
    }

    override fun restore(value: ByteArray): Settings? {
      // Another version of the app may have left it.
      val place = runCatching { ObjectInputStream(value.inputStream()).readObject() as Place }.getOrNull() ?: return null
      return Settings(frontend, scope, place.page).apply {
        trail.clear()
        trail += place.trail
        atList = place.atList
        navShown = place.navShown
      }
    }
  }
}

/** The visit of [Settings.visits] a page is shown for. */
internal val LocalVisit = staticCompositionLocalOf { 0 }

/** Whether the chat drawer opens from the left. */
class ChatOnLeft(val value: Boolean, val onChange: (Boolean) -> Unit)

/** The settings over the whole screen while [open]. [onPull] learns whether they're pulled down off what is behind. */
@Composable
fun SettingsOverlay(
  open: Boolean,
  frontend: Frontend?,
  scope: CoroutineScope,
  chatOnLeft: ChatOnLeft,
  onClose: () -> Unit,
  initialPage: Page? = null,
  onPull: (Boolean) -> Unit = {},
) =
  AnimatedVisibility(
    open && frontend != null,
    enter = slideInVertically(tween(200)) { it },
    exit = slideOutVertically(tween(200)) { it },
  ) {
    if (frontend == null) return@AnimatedVisibility
    val state =
      rememberSaveable(frontend, saver = Settings.Saver(frontend, scope)) {
        Settings(frontend, scope, initialPage)
      }
    val pull = remember { Animatable(0f) }
    LaunchedEffect(open) { if (open) pull.animateTo(0f) }
    val pulled by remember { derivedStateOf { pull.value > 0 } }
    val currentOnPull by rememberUpdatedState(onPull)
    if (pulled) {
      DisposableEffect(Unit) {
        currentOnPull(true)
        onDispose { currentOnPull(false) }
      }
    }
    BackHandler { if (!state.goBack()) onClose() }
    Column(
      Modifier.fillMaxSize()
        .offset { IntOffset(0, pull.value.roundToInt()) }
        .background(Colors.layoutBody)
        .pointerInput(Unit) {}
        .imePadding()
    ) {
      Header(pull, { state.navOpen = !state.navOpen }, onClose)
      BoxWithConstraints(Modifier.fillMaxSize().clipToBounds()) {
        CompositionLocalProvider(LocalWide provides (maxWidth >= 768.dp)) { Body(state, chatOnLeft) }
      }
    }
  }

/** The title, which pulls the settings down by [pull] and, far or fast enough, closes them. */
@Composable
private fun Header(pull: Animatable<Float, AnimationVector1D>, onMenu: () -> Unit, onClose: () -> Unit) {
  val density = LocalDensity.current
  val scope = rememberCoroutineScope()
  Row(
    Modifier.fillMaxWidth()
      .height(50.dp)
      .background(Colors.layoutFooter)
      .draggable(
        rememberDraggableState { scope.launch { pull.snapTo((pull.value + it).coerceAtLeast(0f)) } },
        Orientation.Vertical,
        onDragStopped = { velocity ->
          if (density.passes(pull.value, velocity, 200.dp)) onClose() else scope.launch { pull.animateTo(0f, tween(200)) }
        },
      ),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    HeaderButton(Icons.bars, tr(R.string.settings_menu), 22.dp, onMenu)
    Text(tr(R.string.layout_header_settings), Modifier.weight(1f).semantics { heading() })
    HeaderButton(Icons.closeDown, tr(R.string.settings_close), 25.6.dp, onClose)
  }
}

/** Whether a drag of [distance], let go at [velocity], goes on by itself: past [threshold], or a swipe. */
private fun Density.passes(distance: Float, velocity: Float, threshold: Dp) =
  distance > threshold.toPx() || (distance > SWIPE.toPx() && velocity > SWIPE_VELOCITY.toPx())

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
  val drag =
    Modifier.draggable(
      rememberDraggableState { scope.launch { offset.snapTo((offset.value + it).coerceIn(closed, 0f)) } },
      Orientation.Horizontal,
      onDragStopped = { velocity ->
        val open = settings.navOpen
        val passes =
          if (open) density.passes(-offset.value, -velocity, 100.dp)
          else density.passes(offset.value - closed, velocity, 100.dp)
        if (passes) settings.navOpen = !open
        else scope.launch { offset.animateTo(if (open) 0f else closed, tween(200)) }
      },
    )
  Box(Modifier.fillMaxSize()) {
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
    } else {
      // The page's margin beside the panel's edge, wide enough for a finger.
      Box(Modifier.fillMaxHeight().width(NAV_PEEK + 15.dp).systemGestureExclusion().then(drag))
    }
    val shown by remember { derivedStateOf { offset.value > closed } }
    Nav(settings, shown, Modifier.offset { IntOffset(offset.value.roundToInt(), 0) }.then(drag))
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
          .clickable(role = Role.Tab) { settings.pick(section) }
          .padding(horizontal = 8.dp, vertical = 9.dp),
        maxLines = 1,
      )
    }
  }
}
