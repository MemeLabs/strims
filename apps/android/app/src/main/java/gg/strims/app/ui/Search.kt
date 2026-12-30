// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.session.DirectoryItem
import gg.strims.app.session.label
import gg.strims.app.session.parseEmbed
import gg.strims.app.session.search
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** The result [step] on from [selected] of [count], round the ends; none selected is -1. */
internal fun nextResult(selected: Int, step: Int, count: Int): Int =
  when {
    count == 0 -> -1
    selected < 0 -> if (step > 0) 0 else count - 1
    else -> (selected + step).mod(count)
  }

/**
 * Finds streams in every network by title or channel, or by a link to one elsewhere, over the whole screen while
 * [open]. Pulled down it closes; [onPull] tells whether it's off its place.
 */
@Composable
fun Search(
  open: Boolean,
  listings: List<DirectoryItem>,
  embedNetwork: Network,
  onOpen: (DirectoryItem) -> Unit,
  onClose: () -> Unit,
  initialQuery: String = "",
  onPull: (Boolean) -> Unit = {},
) {
  var query by
    rememberSaveable(stateSaver = TextFieldValue.Saver) {
      mutableStateOf(TextFieldValue(initialQuery, TextRange(initialQuery.length)))
    }
  AnimatedVisibility(
    open,
    enter = slideInVertically(tween(200)) { it },
    exit = slideOutVertically(tween(200)) { it },
  ) {
    val pull = rememberPull(open, onClose)
    val currentOnPull by rememberUpdatedState(onPull)
    val pulled by remember(pull) { derivedStateOf { pull.offset > 0 } }
    DisposableEffect(pulled) {
      currentOnPull(pulled)
      onDispose { currentOnPull(false) }
    }
    // Taps between the results stay off the directory below.
    Box(
      Modifier.fillMaxSize()
        .pointerInput(Unit) {}
        .draggable(
          rememberDraggableState { pull.by(it) },
          Orientation.Vertical,
          onDragStopped = { pull.release(it) },
        )
    ) {
      Column(
        Modifier.fillMaxSize()
          .offset { IntOffset(0, pull.offset.roundToInt()) }
          .background(Colors.layoutBody)
          .imePadding()
      ) {
        Results(
          query,
          onQuery = { query = it },
          listings,
          embedNetwork,
          pull,
          onOpen = {
            query = TextFieldValue()
            onOpen(it)
          },
          onClose,
        )
      }
    }
  }
}

/** How far a panel is pulled down from its place, by a drag on it or by its list past its top. */
@Stable
private class Pull(private val scope: CoroutineScope, private val density: Density, private val close: () -> Unit) :
  NestedScrollConnection {
  var offset by mutableFloatStateOf(0f)
    private set

  private var returning: Job? = null

  /** Moves the panel by [delta], and gives how far it went. */
  fun by(delta: Float): Float {
    returning?.cancel()
    val from = offset
    offset = (from + delta).coerceAtLeast(0f)
    return offset - from
  }

  fun release(velocity: Float) =
    with(density) {
      if (drawerSettlesOpen(true, offset.toDp().value, velocity.toDp().value)) restore() else close()
    }

  fun restore() {
    returning?.cancel()
    returning = scope.launch { animate(offset, 0f, animationSpec = tween(200)) { value, _ -> offset = value } }
  }

  override fun onPreScroll(available: Offset, source: NestedScrollSource) =
    if (source == NestedScrollSource.UserInput && offset > 0) Offset(0f, by(available.y)) else Offset.Zero

  override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource) =
    if (source == NestedScrollSource.UserInput && available.y > 0) Offset(0f, by(available.y)) else Offset.Zero

  override suspend fun onPreFling(available: Velocity): Velocity {
    if (offset == 0f) return Velocity.Zero
    release(available.y)
    return available
  }
}

@Composable
private fun rememberPull(open: Boolean, onClose: () -> Unit): Pull {
  val scope = rememberCoroutineScope()
  val density = LocalDensity.current
  val currentOnClose by rememberUpdatedState(onClose)
  val pull = remember(density) { Pull(scope, density) { currentOnClose() } }
  // Reopened while still on its way out.
  LaunchedEffect(open) { if (open && pull.offset > 0) pull.restore() }
  return pull
}

@Composable
private fun ColumnScope.Results(
  query: TextFieldValue,
  onQuery: (TextFieldValue) -> Unit,
  listings: List<DirectoryItem>,
  embedNetwork: Network,
  pull: Pull,
  onOpen: (DirectoryItem) -> Unit,
  onClose: () -> Unit,
) {
  val text = query.text
  val embed = remember(text) { parseEmbed(text) }
  val found =
    remember(text, listings, embed, embedNetwork) {
      if (embed == null) listings.search(text)
      else listOf(DirectoryItem(embedNetwork, NetworkListingsItem(listing = Listing(embed = embed))))
    }
  // By key, as the listings change underneath.
  var selectedKey by remember(text) { mutableStateOf<String?>(null) }
  val selected = found.indexOfFirst { it.key == selectedKey }
  val list = rememberLazyListState()
  LaunchedEffect(selectedKey) {
    if (selected < 0 || embed != null) return@LaunchedEffect
    val layout = list.layoutInfo
    val shown = layout.visibleItemsInfo.find { it.index == selected }
    if (shown == null || shown.offset < 0 || shown.offset + shown.size > layout.viewportEndOffset)
      list.animateScrollToItem(selected)
  }
  val focus = remember { FocusRequester() }
  LaunchedEffect(Unit) { focus.requestFocus() }
  Row(
    Modifier.fillMaxWidth().background(Colors.layoutFooter).height(48.dp).padding(start = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    SearchBox(
      query,
      onQuery,
      Modifier.weight(1f)
        .onPreviewKeyEvent { event ->
          val step =
            when (event.key) {
              Key.Tab -> if (event.isShiftPressed) -1 else 1
              Key.DirectionDown -> 1
              Key.DirectionUp -> -1
              else -> return@onPreviewKeyEvent false
            }
          if (event.type == KeyEventType.KeyDown)
            selectedKey = found.getOrNull(nextResult(selected, step, found.size))?.key
          true
        }
        .focusRequester(focus),
      onSearch = { found.getOrNull(selected.coerceAtLeast(0))?.let(onOpen) },
    )
    Text(tr(R.string.cancel), Modifier.clickable(role = Role.Button, onClick = onClose).padding(8.dp, 12.dp))
  }
  if (embed != null) {
    EmbedResult(embed, selected == 0) { onOpen(found[0]) }
  } else {
    LazyColumn(Modifier.weight(1f).nestedScroll(pull), list) {
      itemsIndexed(found, { _, it -> it.key }) { i, it -> Result(it, i == selected) { onOpen(it) } }
    }
  }
}

private val DirectoryItem.key: String
  get() = "${network.id}/${item.id}"

private fun Modifier.result(selected: Boolean, onOpen: () -> Unit) =
  fillMaxWidth()
    .background(if (selected) Colors.selectItem else Color.Transparent)
    // Told of every result, false makes each a "not selected" to TalkBack.
    .semantics { if (selected) this.selected = true }
    .clickable(role = Role.Button, onClick = onOpen)
    .padding(10.dp)

@Composable
private fun SearchBox(value: TextFieldValue, onChange: (TextFieldValue) -> Unit, modifier: Modifier, onSearch: () -> Unit) =
  BasicTextField(
    value,
    onChange,
    modifier.describedAs(R.string.common_search),
    textStyle = textStyle(color = Colors.inputText),
    cursorBrush = SolidColor(Colors.inputText),
    singleLine = true,
    keyboardOptions =
      KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        imeAction = ImeAction.Search,
      ),
    keyboardActions = KeyboardActions(onSearch = { onSearch() }),
    decorationBox = { field ->
      val shape = RoundedCornerShape(4.dp)
      Row(
        Modifier.height(32.dp)
          .clip(shape)
          .background(Colors.input)
          .border(1.dp, Color.Black.copy(alpha = 0.25f), shape)
          .padding(horizontal = 8.dp),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
      ) {
        Box(Modifier.weight(1f)) {
          if (value.text.isEmpty()) Text(tr(R.string.directory_searchPlaceholder), color = Colors.inputPlaceholder)
          field()
        }
        Icon(Icons.search, Modifier.size(16.dp))
      }
    },
  )

@Composable
private fun Result(item: DirectoryItem, selected: Boolean, onOpen: () -> Unit) {
  val snippet = item.item.snippet ?: return
  Row(
    Modifier.result(selected, onOpen),
    Arrangement.spacedBy(8.dp),
    Alignment.CenterVertically,
  ) {
    SnippetImage(snippet.channel_logo, Modifier.size(32.dp).clip(CircleShape))
    Column(Modifier.weight(1f), Arrangement.spacedBy(6.4.dp)) {
      val title = snippet.title.trim()
      if (title.isNotEmpty()) Text(title, size = 14.4.sp, maxLines = 1)
      if (snippet.channel_name.isNotEmpty()) Text(snippet.channel_name, size = 14.4.sp, maxLines = 1)
    }
  }
}

@Composable
private fun EmbedResult(embed: Embed, selected: Boolean, onOpen: () -> Unit) {
  val logo =
    when (embed.service) {
      Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP -> R.drawable.angelthump
      Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE -> R.drawable.youtube
      else -> R.drawable.twitch
    }
  Row(
    Modifier.result(selected, onOpen),
    Arrangement.spacedBy(8.dp),
    Alignment.CenterVertically,
  ) {
    Image(painterResource(logo), null, Modifier.size(32.dp))
    Text(tr(R.string.directory_embed, "stream" to tr(embed.label)))
  }
}
