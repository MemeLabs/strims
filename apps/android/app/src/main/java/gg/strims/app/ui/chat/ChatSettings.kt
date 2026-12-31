// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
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
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.ui.Colors
import gg.strims.app.ui.SelectInput
import gg.strims.app.ui.Switch
import gg.strims.app.ui.Text
import gg.strims.app.ui.TextInput
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.UIConfig
import gg.strims.ppspp.proto.UIConfig.AnimateEmotes
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator

private val labelSize = 12.8.sp

private val indicators =
  listOf(
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DISABLED to R.string.chat_settings_indicatorDisabled,
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR to R.string.chat_settings_indicatorBar,
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT to R.string.chat_settings_indicatorDot,
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY to R.string.chat_settings_indicatorArray,
  )

private val animations =
  listOf(
    AnimateEmotes.ANIMATE_EMOTES_SYSTEM to R.string.chat_settings_animateSystem,
    AnimateEmotes.ANIMATE_EMOTES_ALWAYS to R.string.chat_settings_animateAlways,
    AnimateEmotes.ANIMATE_EMOTES_NEVER to R.string.chat_settings_animateNever,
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
  Section(tr(R.string.chat_settings_messagesSection)) {
    toggle(tr(R.string.chat_settings_showTime), ui.show_time) { copy(show_time = it) }
    toggle(tr(R.string.chat_settings_harshIgnore), ui.ignore_mentions) { copy(ignore_mentions = it) }
    toggle(tr(R.string.chat_settings_hideNsfw), ui.hide_nsfw) { copy(hide_nsfw = it) }
    SelectInput(
      tr(R.string.chat_settings_animateEmotes),
      ui.animate_emotes,
      animations.map { (setting, label) -> setting to tr(label) },
      { setting -> configure { it.copy(animate_emotes = setting) } },
      labelSize,
    )
    toggle(tr(R.string.chat_settings_loopAnimatedEmotes), ui.animate_forever) { copy(animate_forever = it) }
    toggle(tr(R.string.chat_settings_disableSpoilers), ui.disable_spoilers) { copy(disable_spoilers = it) }
    toggle(tr(R.string.chat_settings_shortenLinks), ui.shorten_links) { copy(shorten_links = it) }
    toggle(tr(R.string.chat_settings_compactEmoteSpacing), ui.compact_emote_spacing) {
      copy(compact_emote_spacing = it)
    }
    toggle(tr(R.string.chat_settings_normalizeAliasCase), ui.normalize_alias_case) { copy(normalize_alias_case = it) }
    Field(
      tr(R.string.chat_settings_maxMessages),
      "${ui.max_lines}",
      error = { if (parseMaxLines(it) == null) Phrase(R.string.chat_settings_maxMessagesInvalid) else null },
      keyboard = KeyboardType.Number,
    ) { text ->
      parseMaxLines(text)?.let { lines -> configure { it.copy(max_lines = lines) } }
    }
    SelectInput(
      tr(R.string.chat_settings_viewerIndicators),
      ui.user_presence_indicator,
      indicators.map { (style, label) -> style to tr(label) },
      { style -> configure { it.copy(user_presence_indicator = style) } },
      labelSize,
    )
  }
  Section(tr(R.string.chat_settings_highlightsSection)) {
    toggle(tr(R.string.chat_settings_highlightMentions), ui.highlight) { copy(highlight = it) }
    toggle(tr(R.string.chat_settings_focusMentions), ui.focus_mentioned) { copy(focus_mentioned = it) }
    toggle(tr(R.string.chat_settings_taggedVisibility), ui.tagged_visibility) { copy(tagged_visibility = it) }
    Field(
      tr(R.string.chat_settings_customHighlights),
      ui.custom_highlight.joinToString(", "),
      placeholder = tr(R.string.chat_settings_customHighlightsPlaceholder),
      minLines = 2,
    ) { text ->
      configure { it.copy(custom_highlight = parseHighlights(text)) }
    }
  }
  Section(tr(R.string.chat_settings_autocompleteSection)) {
    toggle(tr(R.string.chat_settings_autocompleteHelper), ui.autocomplete_helper) { copy(autocomplete_helper = it) }
    toggle(tr(R.string.chat_settings_emotePreviews), ui.autocomplete_emote_preview) {
      copy(autocomplete_emote_preview = it)
    }
  }
  Section(tr(R.string.chat_settings_formattersSection)) {
    toggle(tr(R.string.chat_settings_greentext), ui.formatter_green) { copy(formatter_green = it) }
    toggle(tr(R.string.chat_settings_emotes), ui.formatter_emote) { copy(formatter_emote = it) }
    toggle(tr(R.string.chat_settings_combos), ui.formatter_combo) { copy(formatter_combo = it) }
  }
  Section(tr(R.string.chat_settings_settingsSection)) {
    toggle(tr(R.string.chat_settings_keepSynced), ui.replicate) { copy(replicate = it) }
  }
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
  error: (String) -> Phrase? = { null },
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
