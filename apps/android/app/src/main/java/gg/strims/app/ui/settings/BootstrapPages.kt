// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.input.KeyboardType
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.settings.isWebSocketUrl
import gg.strims.app.ui.InputError
import gg.strims.app.ui.tr
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.network.v1.bootstrap.Config
import gg.strims.network.v1.bootstrap.CreateBootstrapClientRequest
import gg.strims.network.v1.bootstrap.DeleteBootstrapClientRequest
import gg.strims.network.v1.bootstrap.GetBootstrapClientRequest
import gg.strims.network.v1.bootstrap.SetConfigRequest
import gg.strims.network.v1.bootstrap.UpdateBootstrapClientRequest

@Composable
internal fun BootstrapPage(settings: Settings) {
  val api = settings.frontend.bootstrap
  val config = loaded { api.getConfig().config.required() }
  PageColumn(tr(R.string.settings_bootstrap_config), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val publishing = remember { form.field(saved.enable_publishing) }
      FormGroup(form) {
        ToggleRow(tr(R.string.settings_bootstrap_publishing), publishing)
        Buttons {
          Button(tr(R.string.settings_form_store), form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(publishing.value))) }
          }
        }
        ForwardLink(tr(R.string.settings_bootstrap_clients)) { settings.open(Page.BootstrapClients) }
      }
    }
  }
}

@Composable
internal fun BootstrapClientsPage(settings: Settings) {
  val visit = LocalVisit.current
  val api = settings.frontend.bootstrap
  val task = remember { Task(settings.scope) }
  val clients = loaded { api.listClients().bootstrap_clients }
  TablePage(
    tr(R.string.settings_bootstrap_heading),
    settings.back(Page.BootstrapClients),
    clients,
    task,
    listOf(TableColumn(R.string.settings_form_url)),
    id = { it.id },
    menu = { client ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_bootstrap_deleteError)) {
            api.deleteClient(DeleteBootstrapClientRequest(client.id))
            clients.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_bootstrap_createClient) { settings.open(Page.NewBootstrapClient(empty = false)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewBootstrapClient(empty = true)) },
    shown = { all -> all.filter { it.websocket_options != null } },
    onOpen = { settings.open(Page.EditBootstrapClient(it.id)) },
  ) {
    listOf(it.websocket_options?.url.orEmpty())
  }
}

@Composable
internal fun NewBootstrapClientPage(settings: Settings, page: Page.NewBootstrapClient) =
  PageColumn(tr(R.string.settings_bootstrap_create), if (page.empty) null else settings.back(page)) {
    BootstrapClientForm(settings, page, BootstrapClientWebSocketOptions(), tr(R.string.settings_bootstrap_create)) {
      settings.frontend.bootstrap.createClient(CreateBootstrapClientRequest(it))
    }
  }

@Composable
internal fun EditBootstrapClientPage(settings: Settings, page: Page.EditBootstrapClient) {
  val api = settings.frontend.bootstrap
  val client = loaded { api.getClient(GetBootstrapClientRequest(page.id)).bootstrap_client.required() }
  PageColumn(tr(R.string.settings_bootstrap_edit), settings.back(page)) {
    client.error?.let { InputError(it) }
    client.value?.websocket_options?.let { saved ->
      BootstrapClientForm(settings, page, saved, tr(R.string.settings_bootstrap_update)) {
        api.updateClient(UpdateBootstrapClientRequest(page.id, it))
      }
    }
  }
}

@Composable
private fun BootstrapClientForm(
  settings: Settings,
  page: Page,
  saved: BootstrapClientWebSocketOptions,
  action: String,
  save: suspend (BootstrapClientWebSocketOptions) -> Unit,
) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val url = remember {
    form.field(saved.url) {
      if (it.isBlank()) Phrase(R.string.settings_form_urlRequired)
      else if (!isWebSocketUrl(it)) Phrase(R.string.settings_bootstrap_urlInvalid) else null
    }
  }
  val insecure = remember { form.field(saved.insecure_skip_verify_tls) }
  FormGroup(form) {
    TextRow(
      tr(R.string.settings_form_url),
      url,
      tr(R.string.settings_bootstrap_urlPlaceholder),
      required = true,
      keyboard = KeyboardType.Uri,
    )
    ToggleRow(tr(R.string.settings_bootstrap_insecure), insecure, tr(R.string.settings_bootstrap_insecureDescription))
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(BootstrapClientWebSocketOptions(url.value, insecure.value))
          settings.leave(visit, Page.BootstrapClients)
        }
      }
    }
  }
}
