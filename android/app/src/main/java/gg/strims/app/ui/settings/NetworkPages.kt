// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.session.Invite
import gg.strims.app.session.root
import gg.strims.app.settings.validName
import gg.strims.app.settings.validNetworkName
import gg.strims.app.ui.Colors
import gg.strims.app.ui.InputError
import gg.strims.app.ui.tr
import gg.strims.network.v1.CreateInvitationRequest
import gg.strims.network.v1.CreateNetworkFromInvitationRequest
import gg.strims.network.v1.CreateServerRequest
import gg.strims.network.v1.DeleteNetworkRequest
import gg.strims.network.v1.DeletePeerRequest
import gg.strims.network.v1.GetNetworkRequest
import gg.strims.network.v1.GrantPeerInvitationRequest
import gg.strims.network.v1.ListAliasReservationsRequest
import gg.strims.network.v1.ListPeersRequest
import gg.strims.network.v1.Network
import gg.strims.network.v1.ResetAliasReservationCooldownRequest
import gg.strims.network.v1.ResetPeerRenameCooldownRequest
import gg.strims.network.v1.TogglePeerBanRequest
import gg.strims.network.v1.UpdateAliasRequest
import gg.strims.network.v1.UpdateServerConfigRequest
import gg.strims.network.v1.bootstrap.PublishNetworkToBootstrapPeerRequest
import gg.strims.network.v1.directory.ServerConfig as DirectoryConfig
import gg.strims.network.v1.directory.ServerConfig.Integrations
import gg.strims.type.CertificateBody

private val networkColumns = listOf(TableColumn("Name"))

@Composable
internal fun NetworksPage(settings: Settings) {
  val task = remember { Task(settings.scope) }
  val networks = loaded { settings.frontend.networks.list().networks }
  var publishing by remember { mutableStateOf<Network?>(null) }
  val wide = LocalWide.current
  TablePage(
    "Networks",
    null,
    networks,
    task,
    if (wide) networkColumns + TableColumn("Certificate expires") else networkColumns,
    id = { it.id },
    menu = { network ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting ${network.name()}") {
            settings.frontend.networks.delete(DeleteNetworkRequest(network.id))
            networks.reload()
          }
        },
        MenuItem("Create Invite") { settings.open(Page.NetworkInvite(network.id)) },
        MenuItem("Publish") { publishing = network },
      )
    },
    controls = {
      TitleMenu(
        "Add Network",
        MenuItem("Create new network") { settings.open(Page.NewNetwork) },
        MenuItem("Add invite code") { settings.open(Page.JoinNetwork) },
      )
    },
    onOpen = { settings.open(Page.EditNetwork(it.id)) },
  ) { network ->
    val expires = network.certificate?.let { CertificateBody.ADAPTER.decode(it.body).not_after } ?: 0
    listOfNotNull(network.name(), formatTime(expires).takeIf { wide })
  }
  publishing?.let { PublishDialog(settings, it) { publishing = null } }
}

private fun Network.name(): String = root()?.subject?.takeIf(String::isNotEmpty) ?: "unknown"

@Composable
private fun PublishDialog(settings: Settings, network: Network, onClose: () -> Unit) {
  val peers = loaded { settings.frontend.bootstrap.listPeers().peers }
  val form = remember { Form(settings.scope) }
  val peer = remember { form.field<Long?>(null) { if (it == null) "Bootstrap peer is required" else null } }
  Dialog(onClose) {
    Column(Modifier.background(Colors.layoutBody).padding(20.dp)) {
      FormGroup(form) {
        peers.error?.let { InputError(it) }
        val options = peers.value.orEmpty().map { it.peer_id to it.label }
        val placeholder = if (peers.value?.isEmpty() == true) "No bootstrap peers" else "Select bootstrap peer"
        SelectRow("Bootstrap peer", peer, options, placeholder, required = true)
        Buttons {
          Button(tr(R.string.cancel), onClick = onClose)
          Button("Publish Network", !form.busy) {
            form.submit {
              val req = PublishNetworkToBootstrapPeerRequest(peer.value.required(), network.id)
              settings.frontend.bootstrap.publishNetworkToPeer(req)
              onClose()
            }
          }
        }
      }
    }
  }
}

private val aliasProblem: (String) -> String? = {
  if (it.isEmpty() || validName.matches(it)) null else "Name must be 3 to 20 letters, numbers or underscores"
}

@Composable
internal fun NewNetworkPage(settings: Settings) {
  val form = remember { Form(settings.scope) }
  val name = remember {
    form.field("") {
      when {
        it.isBlank() -> "Name is required"
        validNetworkName.matches(it) -> null
        else -> "Name must be 3 to 20 letters, numbers, dots, dashes or underscores"
      }
    }
  }
  val alias = remember { form.field("", aliasProblem) }
  PageColumn("Create Network", settings.back(Page.NewNetwork)) {
    FormGroup(form) {
      TextRow("Name", name, "Enter a network name", required = true)
      TextRow("Alternate Name", alias, tr(R.string.inviteAuth_aliasPlaceholder))
      Buttons {
        Button("Create Network", !form.busy) {
          form.submit {
            val req = CreateServerRequest(name = name.value, alias = alias.value)
            val network = settings.frontend.networks.createServer(req).network.required()
            settings.leave(Page.NewNetwork, Page.EditNetwork(network.id))
          }
        }
      }
    }
  }
}

@Composable
internal fun JoinNetworkPage(settings: Settings) {
  val form = remember { Form(settings.scope) }
  val invite = remember {
    form.field("") {
      if (it.isBlank()) "Invite is required" else if (Invite.parse(it) == null) "Invalid invite string" else null
    }
  }
  val alias = remember { form.field("", aliasProblem) }
  PageColumn("Join Network", settings.back(Page.JoinNetwork)) {
    FormGroup(form) {
      TextRow("Invite string", invite, "Enter an invite string", required = true)
      TextRow("Alternate Name", alias, tr(R.string.inviteAuth_aliasPlaceholder))
      Buttons {
        Button("Join Network", !form.busy) {
          form.submit {
            val parsed = Invite.parse(invite.value).required()
            settings.frontend.networks.createNetworkFromInvitation(
              CreateNetworkFromInvitationRequest(alias = alias.value, invitation_bytes = parsed.encode(parsed.servers))
            )
            settings.leave(Page.JoinNetwork, Page.Networks)
          }
        }
      }
    }
  }
}

/** A page about one network, once it's loaded. */
@Composable
private fun NetworkPage(settings: Settings, page: Page, id: Long, content: @Composable (Network) -> Unit) {
  val network = loaded { settings.frontend.networks.get(GetNetworkRequest(id)).network.required() }
  PageColumn("Edit Network", settings.back(page)) {
    network.error?.let { InputError(it) }
    network.value?.let { content(it) }
  }
}

@Composable
internal fun EditNetworkPage(settings: Settings, page: Page.EditNetwork) =
  NetworkPage(settings, page, page.id) { network ->
    val form = remember { Form(settings.scope) }
    val alias = remember { form.field(network.alias, aliasProblem) }
    FormGroup(form) {
      TextRow(
        "Alternate Name",
        alias,
        tr(R.string.inviteAuth_aliasPlaceholder),
        description = tr(R.string.inviteAuth_aliasDescription),
      )
      Buttons {
        Button("Update Network", !form.busy) {
          form.submit {
            settings.frontend.networks.updateAlias(UpdateAliasRequest(network.id, alias.value))
            settings.leave(page, Page.Networks)
          }
        }
      }
      if (network.server_config != null) {
        ForwardLink("Directory") { settings.open(Page.NetworkDirectory(network.id)) }
        ForwardLink("Icon") { settings.open(Page.NetworkIcon(network.id)) }
        ForwardLink("Peers") { settings.open(Page.NetworkPeers(network.id)) }
        ForwardLink("Alias reservations") { settings.open(Page.NetworkAliases(network.id)) }
      }
    }
  }

@Composable
internal fun NetworkDirectoryPage(settings: Settings, page: Page.NetworkDirectory) =
  NetworkPage(settings, page, page.id) { network ->
    val config = network.server_config ?: return@NetworkPage
    val saved = config.directory?.integrations
    val form = remember { Form(settings.scope) }
    val angelthump = remember { form.field(saved?.angelthump?.enable ?: false) }
    val twitch = remember { form.field(saved?.twitch?.enable ?: false) }
    val twitchId = remember {
      form.field(saved?.twitch?.client_id.orEmpty()) {
        if (twitch.value && it.isBlank()) "Twitch client ID required" else null
      }
    }
    val twitchSecret = remember {
      form.field(saved?.twitch?.client_secret.orEmpty()) {
        if (twitch.value && it.isBlank()) "Twitch client secret required" else null
      }
    }
    val youtube = remember { form.field(saved?.youtube?.enable ?: false) }
    val youtubeKey = remember {
      form.field(saved?.youtube?.public_api_key.orEmpty()) {
        if (youtube.value && it.isBlank()) "YouTube public API key required" else null
      }
    }
    val swarm = remember { form.field(saved?.swarm?.enable ?: false) }
    FormGroup(form) {
      ToggleRow("Allow AngelThump embed", angelthump)
      ToggleRow("Allow Twitch embed", twitch)
      TextRow("Twitch client ID", twitchId, "Enter a Twitch client ID", twitch.value)
      TextRow(
        "Twitch client secret",
        twitchSecret,
        "Enter a Twitch client secret",
        twitch.value,
        keyboard = KeyboardType.Password,
      )
      ToggleRow("Allow YouTube embed", youtube)
      TextRow(
        "YouTube public API key",
        youtubeKey,
        "Enter a YouTube public API key",
        youtube.value,
        keyboard = KeyboardType.Password,
      )
      ToggleRow("Allow swarm embed", swarm)
      Buttons {
        Button("Update Network", !form.busy) {
          form.submit {
            val integrations =
              Integrations(
                Integrations.AngelThump(angelthump.value),
                Integrations.Twitch(twitch.value, twitchId.value, twitchSecret.value),
                Integrations.YouTube(youtube.value, youtubeKey.value),
                Integrations.Swarm(swarm.value),
              )
            val directory = (config.directory ?: DirectoryConfig()).copy(integrations = integrations)
            settings.frontend.networks.updateServerConfig(
              UpdateServerConfigRequest(network.id, config.copy(directory = directory))
            )
            settings.leave(page, Page.EditNetwork(network.id))
          }
        }
      }
    }
  }

@Composable
internal fun NetworkIconPage(settings: Settings, page: Page.NetworkIcon) =
  NetworkPage(settings, page, page.id) { network ->
    val config = network.server_config ?: return@NetworkPage
    val form = remember { Form(settings.scope) }
    val icon = remember { form.field(config.icon, picture()) }
    FormGroup(form) {
      ImageRow("Image", icon)
      Buttons {
        Button("Update Icon", !form.busy) {
          form.submit {
            val req = UpdateServerConfigRequest(network.id, config.copy(icon = icon.value))
            settings.frontend.networks.updateServerConfig(req, IMAGE_TIMEOUT)
            settings.leave(page, Page.EditNetwork(network.id))
          }
        }
      }
    }
  }

@Composable
internal fun NetworkPeersPage(settings: Settings, page: Page.NetworkPeers) {
  val api = settings.frontend.networks
  val task = remember { Task(settings.scope) }
  val peers = loaded { api.listPeers(ListPeersRequest(page.id)).peers.sortedBy { it.alias.lowercase() } }
  val act = { what: String, f: suspend () -> Unit ->
    task.run(what) {
      f()
      peers.reload()
    }
  }
  TablePage(
    "Network peers",
    settings.back(page),
    peers,
    task,
    listOf(TableColumn("Name"), TableColumn("Banned", 0.6f)),
    id = { it.id },
    menu = { peer ->
      val name = peer.alias
      listOf(
        MenuItem(if (peer.is_banned) "Unban" else "Ban") {
          act("Error ${if (peer.is_banned) "unbanning" else "banning"} $name") {
            api.togglePeerBan(TogglePeerBanRequest(peer.id, !peer.is_banned))
          }
        },
        MenuItem("Grant invitation") {
          act("Error granting $name an invitation") { api.grantPeerInvitation(GrantPeerInvitationRequest(peer.id, 1)) }
        },
        MenuItem("Reset rename cooldown") {
          act("Error resetting $name's rename cooldown") {
            api.resetPeerRenameCooldown(ResetPeerRenameCooldownRequest(peer.id))
          }
        },
        MenuItem("Delete") { act("Error deleting $name") { api.deletePeer(DeletePeerRequest(peer.id)) } },
      )
    },
  ) {
    listOf(it.alias, if (it.is_banned) "Yes" else "No")
  }
}

@Composable
internal fun NetworkAliasesPage(settings: Settings, page: Page.NetworkAliases) {
  val api = settings.frontend.networks
  val task = remember { Task(settings.scope) }
  val reservations = loaded {
    api.listAliasReservations(ListAliasReservationsRequest(page.id)).alias_reservations.sortedBy { it.alias.lowercase() }
  }
  TablePage(
    "Network alias reservations",
    settings.back(page),
    reservations,
    task,
    listOf(TableColumn("Name"), TableColumn("State")),
    id = { it.id },
    menu = { reservation ->
      if (reservation.peer_key.size > 0) emptyList()
      else
        listOf(
          MenuItem("Reset cooldown") {
            task.run("Error resetting ${reservation.alias}'s cooldown") {
              api.resetAliasReservationCooldown(ResetAliasReservationCooldownRequest(reservation.id))
              reservations.reload()
            }
          }
        )
    },
  ) {
    val free = it.reserved_until < System.currentTimeMillis() / 1000
    listOf(it.alias, if (it.peer_key.size > 0) "Active" else if (free) "Free" else "On cooldown")
  }
}

@Composable
internal fun NetworkInvitePage(settings: Settings, page: Page.NetworkInvite) {
  val context = LocalContext.current
  val form = remember { Form(settings.scope) }
  val server = remember { form.field(0L) }
  val servers = loaded { settings.frontend.bootstrap.listClients().bootstrap_clients }
  PageColumn("Create Invite", settings.back(page)) {
    FormGroup(form) {
      servers.error?.let { InputError(it) }
      val options = servers.value.orEmpty().mapNotNull { c -> c.websocket_options?.let { c.id to it.url } }
      SelectRow("Bootstrap", server, options, "Select bootstrap")
      Buttons {
        Button("Create Invite", !form.busy) {
          form.submit {
            val res = settings.frontend.networks.createInvitation(CreateInvitationRequest(page.id, server.value))
            val code = res.invitation.required().encodeByteString().base64().trimEnd('=')
            copySecret(context, code, "Invitation code copied to clipboard")
            settings.leave(page, Page.Networks)
          }
        }
      }
    }
  }
}
