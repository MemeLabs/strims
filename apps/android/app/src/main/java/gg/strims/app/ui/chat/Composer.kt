// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.Completion
import gg.strims.app.chat.ROOM_COMMANDS
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.Suggestion
import gg.strims.app.chat.Topic
import gg.strims.app.chat.complete
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import kotlinx.coroutines.delay

/** The composer's height with one line in it. */
val COMPOSER_HEIGHT = 56.dp

private const val SUGGEST_AFTER_MS = 400L
private const val SUGGEST_FOR_MS = 15_000L

private val style = textStyle(12.8.sp, Colors.composerText).copy(lineHeight = 22.4.sp)

@Composable
fun Composer(
  thread: ChatThread,
  config: ChatConfig,
  value: TextFieldValue,
  onChange: (TextFieldValue) -> Unit,
  onSend: (String) -> Unit,
  onEmotes: () -> Unit,
) {
  var focused by remember { mutableStateOf(false) }
  val completion =
    remember(value, thread.users, thread.assets) {
      val commands = if (thread.topic.type == Topic.Type.Room) ROOM_COMMANDS else emptyList()
      if (!value.selection.collapsed) null
      else complete(value.text, value.selection.end, thread.users.values, thread.assets, commands)
    }
  // Suggestions wait for a pause in the typing.
  var paused by remember { mutableStateOf(false) }
  LaunchedEffect(value.text) {
    paused = false
    delay(SUGGEST_AFTER_MS)
    paused = true
    delay(SUGGEST_FOR_MS)
    paused = false
  }

  Box {
    if (completion != null && completion.useful && config.ui.autocomplete_helper && focused && paused) {
      Suggestions(completion, thread.assets, config, Modifier.above()) {
        val (text, cursor) = completion.apply(value.text, it)
        onChange(TextFieldValue(text, TextRange(cursor)))
      }
    }
    Row(
      Modifier.padding(start = 5.dp, top = 5.dp, end = 10.dp, bottom = 5.dp)
        .fillMaxWidth()
        .border(1.dp, Colors.composerBorder, RoundedCornerShape(3.2.dp))
        .padding(start = 5.dp, end = 1.dp),
      verticalAlignment = Alignment.Bottom,
    ) {
      BasicTextField(
        value,
        onValueChange = { next ->
          val typed = next.text.length == value.text.length + 1 && next.text.count { it == '\n' } == 1
          when {
            typed -> {
              val body = next.text.replace("\n", "").trim()
              onChange(TextFieldValue())
              if (body.isNotEmpty()) onSend(body)
            }
            '\n' in next.text -> onChange(next.copy(next.text.replace('\n', ' ')))
            else -> onChange(next)
          }
        },
        Modifier.weight(1f)
          .padding(vertical = 11.dp)
          .onFocusChanged { focused = it.isFocused }
          .describedAs(R.string.chat_message),
        textStyle = style,
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None),
        maxLines = 5,
        cursorBrush = SolidColor(Colors.composerText),
        decorationBox = { field ->
          if (value.text.isEmpty()) {
            BasicText(tr(R.string.chat_composer_placeholder), style = style.copy(color = Colors.composerPlaceholder))
          }
          field()
        },
      )
      val emotes = tr(R.string.chat_drawers_emotes)
      Box(
        Modifier.size(44.dp)
          .semantics { contentDescription = emotes }
          .clickable(role = Role.Button, onClick = onEmotes),
        Alignment.Center,
      ) {
        Icon(Icons.smile, Modifier.size(24.dp))
      }
    }
  }
}

/** Places a node's bottom at its parent's top, taking no room itself. */
private fun Modifier.above() = layout { measurable, constraints ->
  val placeable = measurable.measure(constraints.copy(minHeight = 0))
  layout(placeable.width, 0) { placeable.place(0, -placeable.height, zIndex = 1f) }
}

@Composable
private fun Suggestions(
  completion: Completion,
  assets: RoomAssets,
  config: ChatConfig,
  modifier: Modifier,
  onSelect: (Suggestion) -> Unit,
) {
  val shape = RoundedCornerShape(3.2.dp)
  val previews = remember(config.ui) { config.ui.copy(animate_forever = true) }
  EmoteSurface(
    modifier
      .padding(start = 5.dp, end = 10.dp)
      .fillMaxWidth()
      .shadow(6.dp, shape)
      .clip(shape)
      .background(Colors.input)
      .heightIn(max = 220.dp)
  ) {
    Column(Modifier.verticalScroll(rememberScrollState())) {
      for ((type, suggestions) in completion.suggestions.groupBy { it.type }) {
        val label =
          when (type) {
            Suggestion.Type.Member -> R.string.chat_composer_members
            Suggestion.Type.Tag -> R.string.chat_composer_tags
            Suggestion.Type.Command -> R.string.chat_composer_commands
            Suggestion.Type.Emote -> R.string.chat_composer_emotes
            Suggestion.Type.Modifier -> R.string.chat_composer_modifiers
          }
        BasicText(
          tr(label).uppercase(),
          Modifier.fillMaxWidth().background(Colors.chatMenu).padding(horizontal = 10.dp, vertical = 6.dp),
          style.copy(fontWeight = FontWeight.Bold),
        )
        for (suggestion in suggestions) {
          Row(
            Modifier.fillMaxWidth().clickable { onSelect(suggestion) }.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
          ) {
            val emote = assets.emotes[suggestion.value].takeIf { type == Suggestion.Type.Emote }
            if (emote != null && config.ui.autocomplete_emote_preview) {
              EmoteView(emote.name, previews, Modifier.padding(end = 7.dp))
            }
            BasicText(suggestion.value, style = style)
          }
        }
      }
    }
  }
}
