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
import gg.strims.app.rpc.required
import gg.strims.app.ui.Colors
import gg.strims.app.ui.InputError
import gg.strims.app.ui.Text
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

private val nameColumn = listOf(TableColumn("Title"))

@Composable
internal fun ChatServersPage(settings: Settings) {
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val servers = loaded { api.listServers().servers }
  TablePage(
    "Chat Servers",
    null,
    servers,
    task,
    nameColumn,
    id = { it.id },
    menu = { server ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting the chat server") {
            api.deleteServer(DeleteServerRequest(server.id))
            servers.reload()
          }
        }
      )
    },
    controls = { TitleMenu("Create", MenuItem("Create Server") { settings.open(Page.NewChatServer) }) },
    onOpen = { settings.open(Page.EditChatServer(it.id)) },
  ) {
    listOf(it.room?.name?.takeIf(String::isNotEmpty) ?: "no title")
  }
}

@Composable
internal fun NewChatServerPage(settings: Settings) =
  PageColumn("Create Server", settings.back(Page.NewChatServer)) {
    ChatServerForm(settings, Server(), "Create Server") { key, room ->
      val res = settings.frontend.chatServers.createServer(CreateServerRequest(key, room))
      settings.leave(Page.NewChatServer, Page.EditChatServer(res.server.required().id))
    }
  }

@Composable
internal fun EditChatServerPage(settings: Settings, page: Page.EditChatServer) {
  val api = settings.frontend.chatServers
  val server = loaded { api.getServer(GetServerRequest(page.id)).server.required() }
  PageColumn("Edit Server", settings.back(page)) {
    server.error?.let { InputError(it) }
    server.value?.let { saved ->
      ChatServerForm(settings, saved, "Update Server") { key, room ->
        api.updateServer(UpdateServerRequest(page.id, key, room))
        settings.leave(page, Page.ChatServers)
      }
    }
  }
}

@Composable
private fun ChatServerForm(settings: Settings, saved: Server, action: String, save: suspend (ByteString, Room) -> Unit) {
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.room?.name.orEmpty(), required("Name is required")) }
  val network = remember { form.field(saved.network_key.takeIf { it.size > 0 }, networkRequired) }
  FormGroup(form) {
    TextRow("Name", name, "Enter a chat room name", required = true)
    NetworkRow(settings, "Network", network)
    Buttons {
      Button(action, form.dirty && !form.busy) {
        form.submit { save(network.value.required(), (saved.room ?: Room()).copy(name = name.value)) }
      }
    }
    if (saved.id != 0L) {
      ForwardLink("Server Icon") { settings.open(Page.ChatServerIcon(saved.id)) }
      ForwardLink("Emotes") { settings.open(Page.Emotes(saved.id)) }
      ForwardLink("Emote modifiers") { settings.open(Page.Modifiers(saved.id)) }
      ForwardLink("Tags") { settings.open(Page.Tags(saved.id)) }
    }
  }
}

@Composable
internal fun ChatServerIconPage(settings: Settings, page: Page.ChatServerIcon) {
  val api = settings.frontend.chatServers
  // The icon is null until the server has one.
  val saved = loaded { api.getServerIcon(GetServerIconRequest(page.server), IMAGE_TIMEOUT) }
  PageColumn("Edit Server Icon", settings.back(page)) {
    saved.error?.let { InputError(it) }
    saved.value?.let { res ->
      val form = remember { Form(settings.scope) }
      val icon = remember { form.field(res.server_icon?.image?.takeIf { it.data_.size > 0 }, picture()) }
      FormGroup(form) {
        ImageRow("Image", icon)
        Buttons {
          Button("Update Server Icon", !form.busy) {
            form.submit {
              api.updateServerIcon(UpdateServerIconRequest(page.server, icon.value), IMAGE_TIMEOUT)
              settings.leave(page, Page.EditChatServer(page.server))
            }
          }
        }
      }
    }
  }
}

@Composable
internal fun ModifiersPage(settings: Settings, page: Page.Modifiers) {
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val modifiers = loaded { api.listModifiers(ListModifiersRequest(page.server)).modifiers }
  TablePage(
    "Emote Modifiers",
    settings.back(page),
    modifiers,
    task,
    nameColumn,
    id = { it.id },
    menu = { modifier ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting the modifier") {
            api.deleteModifier(DeleteModifierRequest(page.server, modifier.id))
            modifiers.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu("Create", MenuItem("Create Modifier") { settings.open(Page.NewModifier(page.server, empty = false)) })
    },
    onEmpty = { settings.leave(page, Page.NewModifier(page.server, empty = true)) },
    onOpen = { settings.open(Page.EditModifier(page.server, it.id)) },
  ) {
    listOf(it.name)
  }
}

@Composable
internal fun NewModifierPage(settings: Settings, page: Page.NewModifier) =
  PageColumn("Create Modifier", settings.back(page)) {
    ModifierForm(settings, page, page.server, EmoteModifier(), "Create Modifier") {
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
  PageColumn("Edit Modifier", settings.back(page)) {
    modifier.error?.let { InputError(it) }
    modifier.value?.let { saved ->
      ModifierForm(settings, page, page.server, saved, "Update Modifier") {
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
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.name, required("Name is required")) }
  val priority = remember { form.field("${saved.priority}", wholeNumber(0L..UInt.MAX_VALUE.toLong(), WHOLE_NUMBER)) }
  val wrappers = remember { form.field("${saved.extra_wrap_count}", wrapperCount) }
  val internal = remember { form.field(saved.internal_) }
  val chance = remember {
    form.field("${saved.proc_chance}") { if (it.isBlank() || it.toDoubleOrNull() != null) null else "Enter a number" }
  }
  FormGroup(form) {
    TextRow("Name", name, "Enter a modifier name", required = true)
    NumberRow("Priority", priority, "Enter a modifier priority")
    NumberRow("Extra Wrappers", wrappers, "Enter a number of extra wrapper elements to render")
    StyleSheetRow(saved.style_sheet)
    ToggleRow("Internal", internal)
    TextRow(
      "Proc chance",
      chance,
      "Chance of randomly occurring in a message",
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
          settings.leave(page, Page.Modifiers(server))
        }
      }
    }
  }
}

internal const val WHOLE_NUMBER = "Enter a whole number, 0 or more"

internal val wrapperCount: (String) -> String? = {
  when (it.trim().ifEmpty { "0" }.toLongOrNull()) {
    null,
    in Long.MIN_VALUE..-1 -> WHOLE_NUMBER
    in 0..10 -> null
    else -> "Rendering too many elements will degrade performance"
  }
}

/** A style sheet as it is: the node takes it compiled, which needs the web UI's Sass. */
@Composable
internal fun StyleSheetRow(sheet: StyleSheet?) {
  if (sheet == null || sheet.scss.isEmpty() && sheet.assets.isEmpty()) return
  LabelRow("SCSS", description = "Styles are edited in the web UI. They're kept as they are here.") {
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
      Text("Assets: ${sheet.assets.joinToString { it.name }}", Modifier.padding(top = 8.dp), 12.8.sp)
    }
  }
}

@Composable
internal fun TagsPage(settings: Settings, page: Page.Tags) {
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val tags = loaded { api.listTags(ListTagsRequest(page.server)).tags }
  TablePage(
    "Emote Tags",
    settings.back(page),
    tags,
    task,
    nameColumn,
    id = { it.id },
    menu = { tag ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting the tag") {
            api.deleteTag(DeleteTagRequest(page.server, tag.id))
            tags.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu("Create", MenuItem("Create Tag") { settings.open(Page.NewTag(page.server, empty = false)) })
    },
    onEmpty = { settings.leave(page, Page.NewTag(page.server, empty = true)) },
    onOpen = { settings.open(Page.EditTag(page.server, it.id)) },
  ) {
    listOf(it.name)
  }
}

@Composable
internal fun NewTagPage(settings: Settings, page: Page.NewTag) =
  PageColumn("Create Tag", settings.back(page)) {
    TagForm(settings, page, page.server, Tag(), "Create Tag") {
      settings.frontend.chatServers.createTag(CreateTagRequest(page.server, it.name, it.color, it.sensitive))
    }
  }

@Composable
internal fun EditTagPage(settings: Settings, page: Page.EditTag) {
  val api = settings.frontend.chatServers
  val tag = loaded { api.getTag(GetTagRequest(page.id)).tag.required() }
  PageColumn("Edit Tag", settings.back(page)) {
    tag.error?.let { InputError(it) }
    tag.value?.let { saved ->
      TagForm(settings, page, page.server, saved, "Update Tag") {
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
  val form = remember { Form(settings.scope) }
  val name = remember { form.field(saved.name, required("Name is required")) }
  val color = remember { form.field(saved.color, required("Color is required")) }
  val sensitive = remember { form.field(saved.sensitive) }
  FormGroup(form) {
    TextRow("Name", name, "Enter a tag name", required = true)
    TextRow("Color", color, "Enter a color code", required = true)
    ToggleRow("Sensitive", sensitive)
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(saved.copy(name = name.value, color = color.value, sensitive = sensitive.value))
          settings.leave(page, Page.Tags(server))
        }
      }
    }
  }
}
