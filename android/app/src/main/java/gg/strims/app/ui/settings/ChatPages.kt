// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.ui.Colors
import gg.strims.app.ui.InputError
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.CreateModifierRequest
import gg.strims.ppspp.proto.CreateServerRequest
import gg.strims.ppspp.proto.CreateTagRequest
import gg.strims.ppspp.proto.DeleteModifierRequest
import gg.strims.ppspp.proto.DeleteServerRequest
import gg.strims.ppspp.proto.DeleteTagRequest
import gg.strims.ppspp.proto.GetModifierRequest
import gg.strims.ppspp.proto.GetServerIconRequest
import gg.strims.ppspp.proto.GetServerRequest
import gg.strims.ppspp.proto.GetTagRequest
import gg.strims.ppspp.proto.ListModifiersRequest
import gg.strims.ppspp.proto.ListTagsRequest
import gg.strims.ppspp.proto.Modifier as EmoteModifier
import gg.strims.ppspp.proto.Room
import gg.strims.ppspp.proto.Server
import gg.strims.ppspp.proto.StyleSheet
import gg.strims.ppspp.proto.Tag
import gg.strims.ppspp.proto.UpdateModifierRequest
import gg.strims.ppspp.proto.UpdateServerIconRequest
import gg.strims.ppspp.proto.UpdateServerRequest
import gg.strims.ppspp.proto.UpdateTagRequest
import okio.ByteString

private val nameColumn = listOf(TableColumn(R.string.settings_form_title))

@Composable
internal fun ChatServersPage(settings: Settings) {
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val servers = loaded { api.listServers().servers }
  TablePage(
    tr(R.string.settings_chat_heading),
    null,
    servers,
    task,
    nameColumn,
    id = { it.id },
    menu = { server ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_chat_deleteError)) {
            api.deleteServer(DeleteServerRequest(server.id))
            servers.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_chat_create) { settings.open(Page.NewChatServer) },
      )
    },
    onOpen = { settings.open(Page.EditChatServer(it.id)) },
  ) {
    listOf(it.room?.name?.takeIf(String::isNotEmpty) ?: tr(R.string.settings_form_untitled))
  }
}

@Composable
internal fun NewChatServerPage(settings: Settings) =
  PageColumn(tr(R.string.settings_chat_create), settings.back(Page.NewChatServer)) {
    val visit = LocalVisit.current
    ChatServerForm(settings, Server(), tr(R.string.settings_chat_create)) { key, room ->
      val res = settings.frontend.chatServers.createServer(CreateServerRequest(key, room))
      settings.leave(visit, Page.EditChatServer(res.server.required().id))
    }
  }

@Composable
internal fun EditChatServerPage(settings: Settings, page: Page.EditChatServer) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val server = loaded { api.getServer(GetServerRequest(page.id)).server.required() }
  PageColumn(tr(R.string.settings_chat_edit), settings.back(page)) {
    server.error?.let { InputError(it) }
    server.value?.let { saved ->
      ChatServerForm(settings, saved, tr(R.string.settings_chat_update)) { key, room ->
        api.updateServer(UpdateServerRequest(page.id, key, room))
        settings.leave(visit, Page.ChatServers)
      }
    }
  }
}

@Composable
private fun ChatServerForm(settings: Settings, saved: Server, action: String, save: suspend (ByteString, Room) -> Unit) {
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.room?.name.orEmpty(), required(R.string.common_nameRequired)) }
  val network = remember { form.field(saved.network_key.takeIf { it.size > 0 }, networkRequired) }
  FormGroup(form) {
    TextRow(tr(R.string.settings_form_name), name, tr(R.string.settings_chat_namePlaceholder), required = true)
    NetworkRow(settings, tr(R.string.settings_form_network), network)
    Buttons {
      Button(action, form.dirty && !form.busy) {
        form.submit { save(network.value.required(), (saved.room ?: Room()).copy(name = name.value)) }
      }
    }
    if (saved.id != 0L) {
      ForwardLink(tr(R.string.settings_chat_icon)) { settings.open(Page.ChatServerIcon(saved.id)) }
      ForwardLink(tr(R.string.settings_emotes_heading)) { settings.open(Page.Emotes(saved.id)) }
      ForwardLink(tr(R.string.settings_modifiers_heading)) { settings.open(Page.Modifiers(saved.id)) }
      ForwardLink(tr(R.string.settings_tags_tags)) { settings.open(Page.Tags(saved.id)) }
    }
  }
}

@Composable
internal fun ChatServerIconPage(settings: Settings, page: Page.ChatServerIcon) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  // The icon is null until the server has one.
  val saved = loaded { api.getServerIcon(GetServerIconRequest(page.server), IMAGE_TIMEOUT) }
  PageColumn(tr(R.string.settings_chat_editIcon), settings.back(page)) {
    saved.error?.let { InputError(it) }
    saved.value?.let { res ->
      val form = remember { Form(settings.scope) }
      val icon = remember { form.field(res.server_icon?.image?.takeIf { it.data_.size > 0 }, picture()) }
      FormGroup(form) {
        ImageRow(tr(R.string.settings_form_image), icon)
        Buttons {
          Button(tr(R.string.settings_chat_updateIcon), !form.busy) {
            form.submit {
              api.updateServerIcon(UpdateServerIconRequest(page.server, icon.value), IMAGE_TIMEOUT)
              settings.leave(visit, Page.EditChatServer(page.server))
            }
          }
        }
      }
    }
  }
}

@Composable
internal fun ModifiersPage(settings: Settings, page: Page.Modifiers) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val modifiers = loaded { api.listModifiers(ListModifiersRequest(page.server)).modifiers }
  TablePage(
    tr(R.string.settings_modifiers_heading),
    settings.back(page),
    modifiers,
    task,
    nameColumn,
    id = { it.id },
    menu = { modifier ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_modifiers_deleteError)) {
            api.deleteModifier(DeleteModifierRequest(page.server, modifier.id))
            modifiers.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_modifiers_create) { settings.open(Page.NewModifier(page.server, empty = false)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewModifier(page.server, empty = true)) },
    onOpen = { settings.open(Page.EditModifier(page.server, it.id)) },
  ) {
    listOf(it.name)
  }
}

@Composable
internal fun NewModifierPage(settings: Settings, page: Page.NewModifier) =
  PageColumn(tr(R.string.settings_modifiers_create), settings.back(page)) {
    ModifierForm(settings, page, page.server, EmoteModifier(), tr(R.string.settings_modifiers_create)) {
      settings.frontend.chatServers.createModifier(
        CreateModifierRequest(
          page.server,
          it.name,
          it.priority,
          it.internal_,
          it.extra_wrap_count,
          it.proc_chance,
          it.style_sheet,
        )
      )
    }
  }

@Composable
internal fun EditModifierPage(settings: Settings, page: Page.EditModifier) {
  val api = settings.frontend.chatServers
  val modifier = loaded { api.getModifier(GetModifierRequest(page.id), IMAGE_TIMEOUT).modifier.required() }
  PageColumn(tr(R.string.settings_modifiers_edit), settings.back(page)) {
    modifier.error?.let { InputError(it) }
    modifier.value?.let { saved ->
      ModifierForm(settings, page, page.server, saved, tr(R.string.settings_modifiers_update)) {
        api.updateModifier(
          UpdateModifierRequest(
            page.server,
            page.id,
            it.name,
            it.priority,
            it.internal_,
            it.extra_wrap_count,
            it.proc_chance,
            it.style_sheet,
          ),
          IMAGE_TIMEOUT,
        )
      }
    }
  }
}

@Composable
private fun ModifierForm(
  settings: Settings,
  page: Page,
  server: Long,
  saved: EmoteModifier,
  action: String,
  save: suspend (EmoteModifier) -> Unit,
) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.name, required(R.string.common_nameRequired)) }
  val priority = remember { form.field("${saved.priority.toUInt()}", wholeNumber(0L..UInt.MAX_VALUE.toLong())) }
  val wrappers = remember { form.field("${saved.extra_wrap_count}", wrapperCount) }
  val internal = remember { form.field(saved.internal_) }
  val chance = remember {
    form.field("${saved.proc_chance}") {
      if (it.isBlank() || it.toDoubleOrNull() != null) null else Phrase(R.string.settings_form_number)
    }
  }
  FormGroup(form) {
    TextRow(tr(R.string.settings_form_name), name, tr(R.string.settings_modifiers_namePlaceholder), required = true)
    NumberRow(tr(R.string.settings_modifiers_priority), priority, tr(R.string.settings_modifiers_priorityPlaceholder))
    NumberRow(
      tr(R.string.settings_chatStyle_extraWrappers),
      wrappers,
      tr(R.string.settings_chatStyle_extraWrappersPlaceholder),
    )
    StyleSheetRow(saved.style_sheet)
    ToggleRow(tr(R.string.settings_modifiers_internal), internal)
    TextRow(
      tr(R.string.settings_modifiers_procChance),
      chance,
      tr(R.string.settings_modifiers_procChancePlaceholder),
      keyboard = KeyboardType.Decimal,
      enabled = internal.value,
    )
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(
            saved.copy(
              name = name.value,
              priority = priority.number,
              extra_wrap_count = wrappers.number,
              internal_ = internal.value,
              proc_chance = chance.value.toDoubleOrNull() ?: 0.0,
            )
          )
          settings.leave(visit, Page.Modifiers(server))
        }
      }
    }
  }
}

internal val wrapperCount: (String) -> Phrase? = {
  when (it.trim().ifEmpty { "0" }.toLongOrNull()) {
    null,
    in Long.MIN_VALUE..-1 -> Phrase(R.string.settings_form_wholeNumber)
    in 0..10 -> null
    else -> Phrase(R.string.settings_chatStyle_tooManyWrappers)
  }
}

/** A style sheet as it is: the node takes it compiled, which needs the web UI's Sass. */
@Composable
internal fun StyleSheetRow(sheet: StyleSheet?) {
  if (sheet == null || sheet.scss.isEmpty() && sheet.assets.isEmpty()) return
  LabelRow(tr(R.string.settings_chatStyle_scss), description = tr(R.string.settings_chatStyle_readOnly)) {
    Text(
      sheet.scss,
      Modifier.fillMaxWidth()
        .heightIn(max = 300.dp)
        .background(Colors.inputDisabled, RoundedCornerShape(4.dp))
        .verticalScroll(rememberScrollState())
        .padding(horizontal = 12.8.dp, vertical = 8.dp),
      color = Colors.inputTextDisabled,
    )
    if (sheet.assets.isNotEmpty()) {
      Text(
        tr(R.string.settings_chatStyle_assets, "names" to sheet.assets.joinToString { it.name }),
        Modifier.padding(top = 8.dp),
        12.8.sp,
      )
    }
  }
}

@Composable
internal fun TagsPage(settings: Settings, page: Page.Tags) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val tags = loaded { api.listTags(ListTagsRequest(page.server)).tags }
  TablePage(
    tr(R.string.settings_tags_heading),
    settings.back(page),
    tags,
    task,
    nameColumn,
    id = { it.id },
    menu = { tag ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_tags_deleteError)) {
            api.deleteTag(DeleteTagRequest(page.server, tag.id))
            tags.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_tags_create) { settings.open(Page.NewTag(page.server, empty = false)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewTag(page.server, empty = true)) },
    onOpen = { settings.open(Page.EditTag(page.server, it.id)) },
  ) {
    listOf(it.name)
  }
}

@Composable
internal fun NewTagPage(settings: Settings, page: Page.NewTag) =
  PageColumn(tr(R.string.settings_tags_create), settings.back(page)) {
    TagForm(settings, page, page.server, Tag(), tr(R.string.settings_tags_create)) {
      settings.frontend.chatServers.createTag(CreateTagRequest(page.server, it.name, it.color, it.sensitive))
    }
  }

@Composable
internal fun EditTagPage(settings: Settings, page: Page.EditTag) {
  val api = settings.frontend.chatServers
  val tag = loaded { api.getTag(GetTagRequest(page.id)).tag.required() }
  PageColumn(tr(R.string.settings_tags_edit), settings.back(page)) {
    tag.error?.let { InputError(it) }
    tag.value?.let { saved ->
      TagForm(settings, page, page.server, saved, tr(R.string.settings_tags_update)) {
        api.updateTag(UpdateTagRequest(page.server, page.id, it.name, it.color, it.sensitive))
      }
    }
  }
}

@Composable
private fun TagForm(
  settings: Settings,
  page: Page,
  server: Long,
  saved: Tag,
  action: String,
  save: suspend (Tag) -> Unit,
) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.name, required(R.string.common_nameRequired)) }
  val color = remember { form.field(saved.color, required(R.string.settings_tags_colorRequired)) }
  val sensitive = remember { form.field(saved.sensitive) }
  FormGroup(form) {
    TextRow(tr(R.string.settings_form_name), name, tr(R.string.settings_tags_namePlaceholder), required = true)
    TextRow(tr(R.string.settings_tags_color), color, tr(R.string.settings_tags_colorPlaceholder), required = true)
    ToggleRow(tr(R.string.settings_tags_sensitive), sensitive)
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(saved.copy(name = name.value, color = color.value, sensitive = sensitive.value))
          settings.leave(visit, Page.Tags(server))
        }
      }
    }
  }
}
