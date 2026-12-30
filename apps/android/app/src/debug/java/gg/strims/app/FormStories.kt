// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import gg.strims.app.ui.Colors
import gg.strims.app.ui.settings.Button
import gg.strims.app.ui.settings.Buttons
import gg.strims.app.ui.settings.Form
import gg.strims.app.ui.settings.FormGroup
import gg.strims.app.ui.settings.ImageRow
import gg.strims.app.ui.settings.LocalWide
import gg.strims.app.ui.settings.MenuItem
import gg.strims.app.ui.settings.PageColumn
import gg.strims.app.ui.settings.SearchBox
import gg.strims.app.ui.settings.SelectRow
import gg.strims.app.ui.settings.TableColumn
import gg.strims.app.ui.settings.TablePage
import gg.strims.app.ui.settings.TagsRow
import gg.strims.app.ui.settings.Task
import gg.strims.app.ui.settings.TextRow
import gg.strims.app.ui.settings.TitleMenu
import gg.strims.app.ui.settings.ToggleRow
import gg.strims.app.ui.settings.loaded
import gg.strims.app.ui.settings.picture
import gg.strims.app.ui.settings.required

/** The settings' parts, as wide as the window has them. */
internal val formStories: Array<Pair<String, @Composable () -> Unit>> =
  arrayOf(
    "form_errors" to { SettingsPart { FormStory(refused = true) } },
    "form_select" to { SettingsPart { FormStory(select = true) } },
    "form_tags" to { SettingsPart { FormStory(tags = true) } },
    "form_table" to { SettingsPart { TableStory() } },
  )

@Composable
private fun SettingsPart(content: @Composable () -> Unit) =
  BoxWithConstraints(Modifier.fillMaxSize().background(Colors.layoutBody).systemBarsPadding()) {
    CompositionLocalProvider(LocalWide provides (maxWidth >= 768.dp), content)
  }

@Composable
private fun FormStory(refused: Boolean = false, select: Boolean = false, tags: Boolean = false) {
  val scope = rememberCoroutineScope()
  val form = remember { Form(scope) }
  val name = remember { form.field(if (refused) "" else "lobby", required(R.string.common_nameRequired)) }
  val description = remember { form.field("One line\nand another\nand a third, below the two that show") }
  val network = remember {
    form.field(if (refused) null else 8) { if (it == null) Phrase(R.string.settings_form_networkRequired) else null }
  }
  val labels = remember { form.tags(listOf("speedrun", "any%", "a tag long enough to take a row of its own", "x")) }
  val image = remember { form.field(null, picture()) }
  val enabled = remember { form.field(true) }
  if (refused) LaunchedEffect(form) { form.submit {} }
  PageColumn("Create channel", onBack = {}) {
    FormGroup(form) {
      if (tags) {
        TagsRow("Labels", labels, listOf("retro", "comfy", "music", "late night"), initiallyOpen = true)
      } else {
        TextRow("Name", name, "Enter a name", required = true)
        val networks = (1..12).map { it to "Network $it" }
        SelectRow("Network", network, networks, "Select network", required = true, initiallyOpen = select)
        TagsRow("Labels", labels)
      }
      ToggleRow("Enable", enabled, "Whether anyone can use it.")
      if (refused) ImageRow("Image", image)
      TextRow("Description", description, minLines = 2, prose = true)
      Buttons { Button("Create channel") {} }
    }
  }
}

private class Row(val id: Long, val name: String, val labels: List<String>)

private val rows =
  listOf(
    Row(1, "ComfyCat", listOf("animated", "wide")),
    Row(2, "BasedGod", emptyList()),
    Row(3, "AnEmoteWithANameTooLongForAPhoneToShowAtOnce", listOf("seasonal", "a label long enough to run on", "wide")),
  )

@Composable
private fun TableStory() {
  val scope = rememberCoroutineScope()
  val emotes = loaded { rows }
  val task = remember { Task(scope) }
  val wide = LocalWide.current
  TablePage(
    "Emotes",
    onBack = {},
    emotes,
    task,
    listOfNotNull(
      TableColumn(R.string.settings_form_title),
      TableColumn(R.string.settings_form_labels).takeIf { wide },
    ),
    id = { it.id },
    menu = { listOf(MenuItem(R.string.common_delete) {}) },
    controls = {
      SearchBox("Search emotes", "o", {}, Modifier.weight(1f, fill = false))
      TitleMenu("Create", MenuItem(R.string.settings_emotes_create) {})
    },
    labels = if (wide) Row::labels else null,
  ) {
    listOf(it.name)
  }
}
