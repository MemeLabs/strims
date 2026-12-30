// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.input.KeyboardType
import gg.strims.app.rpc.required
import gg.strims.app.settings.isWebSocketUrl
import gg.strims.app.ui.InputError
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
  PageColumn("Edit Bootstrap Config", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val publishing = remember { form.field(saved.enable_publishing) }
      FormGroup(form) {
        ToggleRow("Enable publishing", publishing)
        Buttons {
          Button("Store Config", form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(publishing.value))) }
          }
        }
        ForwardLink("Bootstrap clients") { settings.open(Page.BootstrapClients) }
      }
    }
  }
}

@Composable
internal fun BootstrapClientsPage(settings: Settings) {
  val api = settings.frontend.bootstrap
  val task = remember { Task(settings.scope) }
  val clients = loaded { api.listClients().bootstrap_clients.filter { it.websocket_options != null } }
  TablePage(
    "Bootstraps",
    settings.back(Page.BootstrapClients),
    clients,
    task,
    listOf(TableColumn("URL")),
    id = { it.id },
    menu = { client ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting the bootstrap client") {
            api.deleteClient(DeleteBootstrapClientRequest(client.id))
            clients.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu("Create", MenuItem("Create Client") { settings.open(Page.NewBootstrapClient(empty = false)) })
    },
    onEmpty = { settings.leave(Page.BootstrapClients, Page.NewBootstrapClient(empty = true)) },
    onOpen = { settings.open(Page.EditBootstrapClient(it.id)) },
  ) {
    listOf(it.websocket_options?.url.orEmpty())
  }
}

@Composable
internal fun NewBootstrapClientPage(settings: Settings, page: Page.NewBootstrapClient) =
  PageColumn("Create Bootstrap", settings.back(page)) {
    BootstrapClientForm(settings, page, BootstrapClientWebSocketOptions(), "Create Bootstrap") {
      settings.frontend.bootstrap.createClient(CreateBootstrapClientRequest(it))
    }
  }

@Composable
internal fun EditBootstrapClientPage(settings: Settings, page: Page.EditBootstrapClient) {
  val api = settings.frontend.bootstrap
  val client = loaded { api.getClient(GetBootstrapClientRequest(page.id)).bootstrap_client.required() }
  PageColumn("Edit Bootstrap", settings.back(page)) {
    client.error?.let { InputError(it) }
    client.value?.websocket_options?.let { saved ->
      BootstrapClientForm(settings, page, saved, "Update Bootstrap") {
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
  val form = remember { Form(settings.scope) }
  val url = remember {
    form.field(saved.url) {
      if (it.isBlank()) "URL is required" else if (!isWebSocketUrl(it)) "URL must start ws:// or wss://" else null
    }
  }
  val insecure = remember { form.field(saved.insecure_skip_verify_tls) }
  FormGroup(form) {
    TextRow("URL", url, "Enter a bootstrap url", required = true, keyboard = KeyboardType.Uri)
    ToggleRow("Skip TLS verification", insecure, "Ignore invalid TLS certificates (native clients only)")
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(BootstrapClientWebSocketOptions(url.value, insecure.value))
          settings.leave(page, Page.BootstrapClients)
        }
      }
    }
  }
}
