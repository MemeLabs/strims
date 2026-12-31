// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.R
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.Emoji
import gg.strims.app.chat.EmojiGroup
import gg.strims.app.chat.EmojiSet
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.SKIN_TONES
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.Text
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private val GAP = 8.dp
private val EMOJI_CELL = 28.dp
private const val WAVE = "\uD83D\uDC4B"

/** The emote menu's size, and its bottom's height above the chat's. */
internal data class EmoteMenuPlace(val width: Dp, val height: Dp, val bottom: Dp)

/**
 * Where the emote menu goes over a chat of size [chat] at the bottom of a [layout]: above the composer, or over it
 * where the keyboard or a phone on its side leaves little height.
 */
internal fun placeEmoteMenu(layout: DpSize, chat: DpSize): EmoteMenuPlace {
  val ratio = layout.width / layout.height
  val width = minOf(chat.width - 20.dp, 380.dp)
  val full = layout.height - 20.dp
  return when {
    ratio >= SHORT_RATIO -> EmoteMenuPlace(layout.width - 50.dp, full, 10.dp)
    ratio >= 2 -> EmoteMenuPlace(minOf(layout.width - 20.dp, 480.dp), full, 10.dp)
    ratio >= 0.6f && layout.width < 576.dp -> EmoteMenuPlace(width, full, 10.dp)
    else -> EmoteMenuPlace(width, minOf(chat.height - CHAT_HEADER_HEIGHT - 10.dp, 500.dp), COMPOSER_HEIGHT + 4.dp)
  }
}

/** Emotes in as few rows of [width] as their order allows. */
internal fun <T> rowsOf(items: List<T>, width: Dp, gap: Dp, widthOf: (T) -> Dp): List<List<T>> {
  val rows = mutableListOf<MutableList<T>>()
  var left = 0.dp
  for (item in items) {
    val w = widthOf(item)
    if (rows.isEmpty() || w > left) {
      rows += mutableListOf<T>()
      left = width
    }
    rows.last() += item
    left -= w + gap
  }
  return rows
}

/** What the menu keeps while it's closed. */
@Stable
class EmoteMenuState {
  var query by mutableStateOf("")
  internal val list = LazyListState()
}

/** An emote's name and the room it takes up, with its margins. */
private class Sized(val name: String, val size: DpSize)

private class Category(val key: String, val name: String, val emotes: List<Sized>, val emoji: List<Emoji>)

/** What the menu lists, each a line of it. */
private sealed interface Line {
  data class Heading(val category: Category) : Line

  data class Emotes(val emotes: List<Sized>, val last: Boolean) : Line

  data class Emojis(val emoji: List<Emoji>, val columns: Int) : Line
}

@Composable
private fun emojiGroups(): List<EmojiGroup> {
  val context = LocalContext.current
  return produceState(EmojiSet.get(context).orEmpty(), context) {
      value = withContext(Dispatchers.Default) { EmojiSet.load(context) }
    }
    .value
}

@Composable
fun EmoteMenu(
  state: EmoteMenuState,
  assets: RoomAssets,
  config: ChatConfig,
  onSelect: (String) -> Unit,
  onSkinTone: (String) -> Unit,
  onClose: () -> Unit,
  modifier: Modifier,
) {
  val shape = RoundedCornerShape(3.2.dp)
  val groups = emojiGroups()
  val emotesTitle = tr(R.string.chat_drawers_emotes)
  val room = LocalEmoteRoom.current
  val all =
    remember(assets, room, room?.version) {
      val names = assets.emotes.keys.toList()
      names.zip(room?.sizes(names).orEmpty()) { name, size -> size?.let { Sized(name, it) } }.filterNotNull()
    }
  val categories =
    remember(all, groups, state.query, config.ui.hidden_emotes, emotesTitle) {
      val query = state.query.trim()
      val emotes = all.filter { it.name.contains(query, true) && it.name !in config.ui.hidden_emotes }
      buildList {
          add(Category("emotes", emotesTitle, emotes, emptyList()))
          groups.mapTo(this) { g -> Category(g.key, g.name, emptyList(), g.emoji.filter { it.matches(query) }) }
        }
        .filter { it.emotes.isNotEmpty() || it.emoji.isNotEmpty() }
    }
  Column(
    modifier
      .shadow(6.dp, shape)
      .clip(shape)
      .background(Colors.emoteMenu)
      // Touches here aren't for the messages behind.
      .pointerInput(Unit) {}
  ) {
    Row(Modifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
      Search(state, Modifier.weight(1f))
      SkinTones(config.ui.emoji_skin_tone, onSkinTone)
      Box(
        Modifier.size(40.dp).describedAs(R.string.chat_closeEmotes).clickable(role = Role.Button, onClick = onClose),
        Alignment.Center,
      ) {
        Icon(Icons.close, Modifier.size(24.dp))
      }
    }
    BoxWithConstraints(Modifier.weight(1f)) {
      val width = maxWidth - 60.dp
      val lines =
        remember(categories, width) {
          categories.flatMap { category ->
            val rows = rowsOf(category.emotes, width, 0.dp) { it.size.width }
            val columns = ((width + GAP) / (EMOJI_CELL + GAP)).toInt().coerceAtLeast(1)
            listOf(Line.Heading(category)) +
              rows.map { Line.Emotes(it, last = it === rows.last()) } +
              category.emoji.chunked(columns).map { Line.Emojis(it, columns) }
          }
        }
      Row(Modifier.fillMaxSize()) {
        Nav(categories, lines, state.list)
        EmoteSurface(Modifier.fillMaxSize()) {
          LazyColumn(Modifier.fillMaxSize().padding(start = 8.dp, end = 12.dp), state.list) {
            items(lines) { line ->
              when (line) {
                is Line.Heading ->
                  Text(line.category.name.uppercase(), Modifier.padding(top = 12.dp, bottom = 4.dp), 12.8.sp)
                is Line.Emotes -> EmoteRow(line, config, onSelect)
                is Line.Emojis -> EmojiRow(line, config.ui.emoji_skin_tone, onSelect)
              }
            }
          }
        }
      }
    }
  }
}

@Composable
private fun Search(state: EmoteMenuState, modifier: Modifier) =
  Row(
    modifier
      .padding(start = 6.dp)
      .height(28.dp)
      .background(Colors.emoteMenuControl, RoundedCornerShape(3.2.dp))
      .padding(horizontal = 6.dp),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    val style = textStyle(12.8.sp, Colors.inputText)
    BasicTextField(
      state.query,
      { state.query = it },
      Modifier.weight(1f).onFocusChanged { if (it.isFocused) state.query = "" }.describedAs(R.string.chat_findEmote),
      textStyle = style,
      singleLine = true,
      cursorBrush = SolidColor(Colors.inputText),
      decorationBox = { field ->
        if (state.query.isEmpty()) {
          BasicText(tr(R.string.chat_findEmote), style = style.copy(color = Colors.inputPlaceholder))
        }
        field()
      },
    )
    Icon(Icons.search, Modifier.size(20.dp))
  }

@Composable
private fun SkinTones(tone: String, onSelect: (String) -> Unit) {
  var open by remember { mutableStateOf(false) }
  Box(Modifier.padding(start = 4.dp)) {
    val label = tr(R.string.chat_skinTone)
    ToneButton(tone, Modifier.semantics { contentDescription = label }) { open = true }
    if (open) {
      Popup(
        offset = with(LocalDensity.current) { IntOffset(0, 36.dp.roundToPx()) },
        onDismissRequest = { open = false },
        properties = PopupProperties(focusable = true),
      ) {
        Column(
          Modifier.background(Colors.emoteMenuControl, RoundedCornerShape(bottomStart = 3.2.dp, bottomEnd = 3.2.dp))
            .verticalScroll(rememberScrollState())
        ) {
          for (choice in listOf("") + SKIN_TONES) {
            ToneButton(choice, Modifier.semantics { selected = choice == tone }) {
              open = false
              onSelect(choice)
            }
          }
        }
      }
    }
  }
}

@Composable
private fun ToneButton(tone: String, modifier: Modifier, onClick: () -> Unit) =
  Box(modifier.size(36.dp).clickable(role = Role.Button, onClick = onClick), Alignment.Center) {
    EmojiText(WAVE + tone, 24.dp)
  }

@Composable
private fun Nav(categories: List<Category>, lines: List<Line>, list: LazyListState) {
  val scope = rememberCoroutineScope()
  val headings = remember(lines) { lines.indices.filter { lines[it] is Line.Heading } }
  val current by remember(headings) { derivedStateOf { headings.indexOfLast { it <= list.firstVisibleItemIndex } } }
  Column(
    Modifier.fillMaxHeight().width(40.dp).background(Colors.emoteMenuNav).verticalScroll(rememberScrollState()),
    horizontalAlignment = Alignment.CenterHorizontally,
  ) {
    categories.forEachIndexed { i, category ->
      Box(
        Modifier.size(40.dp, 36.dp)
          .semantics {
            contentDescription = category.name
            selected = i == current
          }
          .clickable(role = Role.Tab) { scope.launch { list.animateScrollToItem(headings[i]) } },
        Alignment.Center,
      ) {
        categoryIcons[category.key]?.let {
          Icon(it, Modifier.size(24.dp), if (i == current) Colors.emoteMenuNavFocus else Colors.emoteMenuNavIcon)
        }
      }
    }
  }
}

@Composable
private fun EmoteRow(row: Line.Emotes, config: ChatConfig, onSelect: (String) -> Unit) =
  Row(
    Modifier.fillMaxWidth().padding(bottom = GAP),
    if (row.last) Arrangement.Start else Arrangement.SpaceBetween,
    Alignment.CenterVertically,
  ) {
    val ui = remember(config.ui) { config.ui.copy(animate_forever = true) }
    for (emote in row.emotes) {
      EmoteView(emote.name, ui, Modifier.clickable(role = Role.Button) { onSelect(emote.name) })
    }
  }

@Composable
private fun EmojiRow(row: Line.Emojis, tone: String, onSelect: (String) -> Unit) =
  Row(Modifier.fillMaxWidth()) {
    for (emoji in row.emoji) {
      val text = emoji.withTone(tone)
      Box(
        Modifier.weight(1f).height(EMOJI_CELL + GAP).clickable(role = Role.Button) { onSelect(text) },
        Alignment.Center,
      ) {
        EmojiText(text, EMOJI_CELL)
      }
    }
    if (row.emoji.size < row.columns) Spacer(Modifier.weight((row.columns - row.emoji.size).toFloat()))
  }

/** An emoji [width] wide, whatever the size of the user's text: the device's are about 1.2 times their font size. */
@Composable
private fun EmojiText(emoji: String, width: Dp) {
  val size = with(LocalDensity.current) { (width / 1.2f).toSp() }
  BasicText(emoji, style = textStyle(size), softWrap = false, overflow = TextOverflow.Visible)
}
