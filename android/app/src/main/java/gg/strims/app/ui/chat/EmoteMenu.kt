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
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.RoomAssets
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.Text
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.Emote

private val GAP = 8.dp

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

@Composable
fun EmoteMenu(
  assets: RoomAssets,
  config: ChatConfig,
  onSelect: (String) -> Unit,
  onClose: () -> Unit,
  modifier: Modifier,
) {
  var query by remember { mutableStateOf("") }
  val shape = RoundedCornerShape(3.2.dp)
  Column(
    modifier
      .shadow(6.dp, shape)
      .clip(shape)
      .background(Colors.emoteMenu)
      // Touches here aren't for the messages behind.
      .pointerInput(Unit) {}
  ) {
    Row(Modifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
      Row(
        Modifier.weight(1f)
          .padding(start = 6.dp)
          .height(28.dp)
          .background(Colors.emoteMenuControl, shape)
          .padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        val style = textStyle(12.8.sp, Colors.inputText)
        BasicTextField(
          query,
          { query = it },
          Modifier.weight(1f).semantics { contentDescription = "Find an emote" },
          textStyle = style,
          singleLine = true,
          cursorBrush = SolidColor(Colors.inputText),
          decorationBox = { field ->
            if (query.isEmpty()) {
              BasicText("Find an emote", style = style.copy(color = Colors.inputPlaceholder))
            }
            field()
          },
        )
        Icon(Icons.search, Modifier.size(20.dp))
      }
      Box(
        Modifier.size(40.dp)
          .semantics { contentDescription = "Close emotes" }
          .clickable(role = Role.Button, onClick = onClose),
        Alignment.Center,
      ) {
        Icon(Icons.close, Modifier.size(24.dp))
      }
    }
    Text(tr(R.string.chat_drawers_emotes).uppercase(), Modifier.padding(start = 8.dp, top = 8.dp, bottom = 4.dp), 12.8.sp)
    BoxWithConstraints(Modifier.weight(1f).padding(start = 8.dp, end = 12.dp)) {
      val density = LocalDensity.current.density
      val width = maxWidth
      val rows =
        remember(assets, query, width, density, config.ui.hidden_emotes) {
          val emotes =
            assets.emotes.values.filter {
              it.name.contains(query.trim(), true) && it.name !in config.ui.hidden_emotes
            }
          rowsOf(emotes, width, GAP) { it.displaySize(density).width }
        }
      LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(GAP)) {
        items(rows) { row -> EmoteRow(row, last = row === rows.last(), config, onSelect) }
      }
    }
  }
}

@Composable
private fun EmoteRow(row: List<Emote>, last: Boolean, config: ChatConfig, onSelect: (String) -> Unit) =
  Row(
    Modifier.fillMaxWidth(),
    if (last) Arrangement.spacedBy(GAP) else Arrangement.SpaceBetween,
    Alignment.CenterVertically,
  ) {
    for (emote in row) {
      EmoteView(
        emote,
        config.ui.animate_forever,
        Modifier.clickable(role = Role.Button) { onSelect(emote.name) },
      )
    }
  }
