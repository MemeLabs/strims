// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.selection.toggleable
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.ui.Colors
import gg.strims.app.ui.SelectInput
import gg.strims.app.ui.Switch
import gg.strims.app.ui.Text
import gg.strims.app.ui.TextInput
import gg.strims.ppspp.proto.UIConfig
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator

private val labelSize = 12.8.sp

private val indicators =
  listOf(
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DISABLED to "Disable",
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR to "Bar",
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT to "Dot",
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY to "Array",
  )

/** The lines typed as a count of messages to keep, or null if they aren't one. */
internal fun parseMaxLines(text: String): Int? = text.trim().toIntOrNull()?.takeIf { it > 0 }

internal fun parseHighlights(text: String): List<String> =
  text.split(',', '\n').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

/** The chat's settings that change something in the app; the web's others are kept as they are. */
@Composable
fun ChatSettings(ui: UIConfig, configure: ((UIConfig) -> UIConfig) -> Unit) {
  val toggle: @Composable (String, Boolean, UIConfig.(Boolean) -> UIConfig) -> Unit = { label, on, set ->
    Toggle(label, on) { value -> configure { it.set(value) } }
  }
  Section("Messages") {
    toggle("Show time", ui.show_time) { copy(show_time = it) }
    toggle("Harsh ignore", ui.ignore_mentions) { copy(ignore_mentions = it) }
    toggle("Hide messages tagged nsfw or nsfl", ui.hide_nsfw) { copy(hide_nsfw = it) }
    toggle("Loop animated emotes forever", ui.animate_forever) { copy(animate_forever = it) }
    toggle("Disable spoilers", ui.disable_spoilers) { copy(disable_spoilers = it) }
    toggle("Shorten long links", ui.shorten_links) { copy(shorten_links = it) }
    toggle("Compact emote spacing", ui.compact_emote_spacing) { copy(compact_emote_spacing = it) }
    toggle("Normalize alias capitalization", ui.normalize_alias_case) { copy(normalize_alias_case = it) }
    Field(
      "Maximum messages",
      "${ui.max_lines}",
      error = { if (parseMaxLines(it) == null) "Maximum messages must be a number above zero" else null },
      keyboard = KeyboardType.Number,
    ) { text ->
      parseMaxLines(text)?.let { lines -> configure { it.copy(max_lines = lines) } }
    }
    SelectInput(
      "Stream viewer indicators",
      ui.user_presence_indicator,
      indicators,
      { style -> configure { it.copy(user_presence_indicator = style) } },
      labelSize,
    )
  }
  Section("Highlights, focus & tags") {
    toggle("Highlight when mentioned", ui.highlight) { copy(highlight = it) }
    toggle("Include mentions when focused", ui.focus_mentioned) { copy(focus_mentioned = it) }
    toggle("Increase visibility of tagged users", ui.tagged_visibility) { copy(tagged_visibility = it) }
    Field(
      "Custom highlights",
      ui.custom_highlight.joinToString(", "),
      placeholder = "Comma separated...",
      minLines = 2,
    ) { text ->
      configure { it.copy(custom_highlight = parseHighlights(text)) }
    }
  }
  Section("Autocomplete") {
    toggle("Autocomplete helper", ui.autocomplete_helper) { copy(autocomplete_helper = it) }
    toggle("Show emote previews", ui.autocomplete_emote_preview) { copy(autocomplete_emote_preview = it) }
  }
  Section("Message formatters") {
    toggle("Greentext", ui.formatter_green) { copy(formatter_green = it) }
    toggle("Emotes", ui.formatter_emote) { copy(formatter_emote = it) }
    toggle("Combos", ui.formatter_combo) { copy(formatter_combo = it) }
  }
  Section("Settings") { toggle("Keep synced", ui.replicate) { copy(replicate = it) } }
}

@Composable
private fun Section(legend: String, content: @Composable () -> Unit) =
  Column(Modifier.fillMaxWidth().padding(bottom = 16.dp)) {
    Text(legend.uppercase(), Modifier.padding(bottom = 4.dp), 17.6.sp, Colors.chatSettingsLegend)
    content()
  }

@Composable
private fun Toggle(label: String, on: Boolean, onChange: (Boolean) -> Unit) =
  Row(
    Modifier.fillMaxWidth()
      .toggleable(on, role = Role.Switch, onValueChange = onChange)
      .padding(vertical = 5.dp),
    Arrangement.spacedBy(8.dp),
  ) {
    Switch(on)
    Text(label.uppercase(), size = labelSize)
  }

/** Text saved once typing is over: at Done, on leaving the field or on closing the settings. */
@Composable
private fun Field(
  label: String,
  value: String,
  placeholder: String = "",
  error: (String) -> String? = { null },
  keyboard: KeyboardType = KeyboardType.Text,
  minLines: Int = 1,
  onSave: (String) -> Unit,
) {
  var text by remember(value) { mutableStateOf(value) }
  var focused by remember { mutableStateOf(false) }
  val focus = LocalFocusManager.current
  val save by rememberUpdatedState { if (text != value && error(text) == null) onSave(text) }
  DisposableEffect(Unit) { onDispose { save() } }
  Column(Modifier.padding(vertical = 5.dp)) {
    TextInput(
      label,
      text,
      { text = it },
      placeholder,
      error(text),
      keyboard = keyboard,
      modifier =
        Modifier.onFocusChanged {
          if (focused && !it.isFocused) save()
          focused = it.isFocused
        },
      onDone = { focus.clearFocus() },
      labelSize = labelSize,
      size = labelSize,
      minLines = minLines,
    )
  }
}
