// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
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
import androidx.compose.ui.window.DialogProperties
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.session.Invite
import gg.strims.app.session.root
import gg.strims.app.settings.validName
import gg.strims.app.settings.validNetworkName
import gg.strims.app.ui.Colors
import gg.strims.app.ui.InputError
import gg.strims.app.ui.LocalToasts
import gg.strims.app.ui.MAX_NETWORK_ICON_BYTES
import gg.strims.app.ui.readPicture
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

private val networkColumns = listOf(TableColumn(R.string.settings_form_name))

@Composable
internal fun NetworksPage(settings: Settings) {
  val task = remember { Task(settings.scope) }
  val networks = loaded { settings.frontend.networks.list().networks }
  var publishing by remember { mutableStateOf<Network?>(null) }
  val wide = LocalWide.current
  TablePage(
    tr(R.string.settings_network_heading),
    null,
    networks,
    task,
    if (wide) networkColumns + TableColumn(R.string.settings_network_certificateExpires) else networkColumns,
    id = { it.id },
    menu = { network ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_network_deleteError, "name" to network.phrase())) {
            settings.frontend.networks.delete(DeleteNetworkRequest(network.id))
            networks.reload()
          }
        },
        MenuItem(R.string.settings_network_createInvite) { settings.open(Page.NetworkInvite(network.id)) },
        MenuItem(R.string.settings_network_publish) { publishing = network },
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.settings_network_add),
        MenuItem(R.string.settings_network_createNew) { settings.open(Page.NewNetwork) },
        MenuItem(R.string.settings_network_addInvite) { settings.open(Page.JoinNetwork) },
      )
    },
    onOpen = { settings.open(Page.EditNetwork(it.id)) },
  ) { network ->
    val expires = network.certificate?.let { CertificateBody.ADAPTER.decode(it.body).not_after } ?: 0
    listOfNotNull(tr(network.phrase()), formatTime(expires).takeIf { wide })
  }
  publishing?.let { PublishDialog(settings, it) { publishing = null } }
}

private fun Network.phrase(): Phrase =
  root()?.subject?.takeIf(String::isNotEmpty)?.let(Phrase::Quote) ?: Phrase(R.string.common_unknown)

@Composable
internal fun PublishDialog(settings: Settings, network: Network, onClose: () -> Unit) {
  val peers = loaded { settings.frontend.bootstrap.listPeers().peers }
  val form = remember { Form(settings.scope) }
  val peer = remember {
    form.field<Long?>(null) { if (it == null) Phrase(R.string.settings_network_peerRequired) else null }
  }
  Dialog(onClose, DialogProperties(dismissOnClickOutside = false, usePlatformDefaultWidth = false)) {
    Column(Modifier.padding(horizontal = 10.dp).widthIn(max = 800.dp).background(Colors.layoutBody).padding(20.dp)) {
      FormGroup(form) {
        peers.error?.let { InputError(it) }
        val options = peers.value.orEmpty().map { it.peer_id to it.label }
        val placeholder =
          if (peers.value?.isEmpty() == true) tr(R.string.settings_network_noPeers)
          else tr(R.string.settings_network_peerPlaceholder)
        SelectRow(tr(R.string.settings_network_peer), peer, options, placeholder, required = true, loading = peers.loading)
        Buttons {
          Button(tr(R.string.cancel), onClick = onClose)
          Button(tr(R.string.settings_network_publishNetwork), !form.busy) {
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

private val aliasProblem: (String) -> Phrase? = {
  if (it.isEmpty() || validName.matches(it)) null else Phrase(R.string.common_nameInvalid)
}

/** The way back from adding a network, if there are others. */
@Composable
private fun backToNetworks(settings: Settings): (() -> Unit)? {
  val networks = loaded { settings.frontend.networks.list().networks }
  return if (networks.value.isNullOrEmpty()) null else ({ settings.open(Page.Networks) })
}

@Composable
internal fun NewNetworkPage(settings: Settings) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val name = remember {
    form.field("") {
      when {
        it.isBlank() -> Phrase(R.string.common_nameRequired)
        validNetworkName.matches(it) -> null
        else -> Phrase(R.string.settings_network_nameInvalid)
      }
    }
  }
  val alias = remember { form.field("", aliasProblem) }
  PageColumn(tr(R.string.settings_network_create), backToNetworks(settings)) {
    FormGroup(form) {
      TextRow(tr(R.string.settings_form_name), name, tr(R.string.settings_network_namePlaceholder), required = true)
      TextRow(tr(R.string.settings_network_alias), alias, tr(R.string.inviteAuth_aliasPlaceholder))
      Buttons {
        Button(tr(R.string.settings_network_create), !form.busy) {
          form.submit {
            val req = CreateServerRequest(name = name.value, alias = alias.value)
            val network = settings.frontend.networks.createServer(req).network.required()
            settings.leave(visit, Page.EditNetwork(network.id))
          }
        }
      }
    }
  }
}

@Composable
internal fun JoinNetworkPage(settings: Settings) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val invite = remember {
    form.field("") {
      if (it.isBlank()) Phrase(R.string.addNetwork_inviteRequired)
      else if (Invite.parse(it) == null) Phrase(R.string.addNetwork_inviteInvalid) else null
    }
  }
  val alias = remember { form.field("", aliasProblem) }
  PageColumn(tr(R.string.settings_network_join), backToNetworks(settings)) {
    FormGroup(form) {
      TextRow(tr(R.string.addNetwork_invite), invite, tr(R.string.addNetwork_invitePlaceholder), required = true)
      TextRow(tr(R.string.settings_network_alias), alias, tr(R.string.inviteAuth_aliasPlaceholder))
      Buttons {
        Button(tr(R.string.settings_network_join), !form.busy) {
          form.submit {
            val parsed = Invite.parse(invite.value).required()
            settings.frontend.networks.createNetworkFromInvitation(
              CreateNetworkFromInvitationRequest(alias = alias.value, invitation_bytes = parsed.encode(parsed.servers))
            )
            settings.leave(visit, Page.Networks)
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
  PageColumn(tr(R.string.settings_network_edit), settings.back(page)) {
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
      val visit = LocalVisit.current
      TextRow(
        tr(R.string.settings_network_alias),
        alias,
        tr(R.string.inviteAuth_aliasPlaceholder),
        description = tr(R.string.inviteAuth_aliasDescription),
      )
      Buttons {
        Button(tr(R.string.settings_network_update), !form.busy) {
          form.submit {
            settings.frontend.networks.updateAlias(UpdateAliasRequest(network.id, alias.value))
            settings.leave(visit, Page.Networks)
          }
        }
      }
      if (network.server_config != null) {
        ForwardLink(tr(R.string.settings_network_directory)) { settings.open(Page.NetworkDirectory(network.id)) }
        ForwardLink(tr(R.string.settings_network_icon)) { settings.open(Page.NetworkIcon(network.id)) }
        ForwardLink(tr(R.string.settings_network_peers)) { settings.open(Page.NetworkPeers(network.id)) }
        ForwardLink(tr(R.string.settings_network_aliases)) { settings.open(Page.NetworkAliases(network.id)) }
      }
    }
  }

@Composable
internal fun NetworkDirectoryPage(settings: Settings, page: Page.NetworkDirectory) =
  NetworkPage(settings, page, page.id) { network ->
    val config = network.server_config ?: return@NetworkPage
    val visit = LocalVisit.current
    val saved = config.directory?.integrations
    val form = remember { Form(settings.scope) }
    val angelthump = remember { form.field(saved?.angelthump?.enable ?: false) }
    val twitch = remember { form.field(saved?.twitch?.enable ?: false) }
    val twitchId = remember {
      form.field(saved?.twitch?.client_id.orEmpty()) {
        if (twitch.value && it.isBlank()) Phrase(R.string.settings_network_twitchIdRequired) else null
      }
    }
    val twitchSecret = remember {
      form.field(saved?.twitch?.client_secret.orEmpty()) {
        if (twitch.value && it.isBlank()) Phrase(R.string.settings_network_twitchSecretRequired) else null
      }
    }
    val youtube = remember { form.field(saved?.youtube?.enable ?: false) }
    val youtubeKey = remember {
      form.field(saved?.youtube?.public_api_key.orEmpty()) {
        if (youtube.value && it.isBlank()) Phrase(R.string.settings_network_youTubeKeyRequired) else null
      }
    }
    val swarm = remember { form.field(saved?.swarm?.enable ?: false) }
    // Their errors are of what the toggle asked before.
    val toggle = { service: Field<Boolean>, fields: List<Field<String>> ->
      { on: Boolean ->
        service.value = on
        fields.forEach { it.clearError() }
      }
    }
    FormGroup(form) {
      ToggleRow(tr(R.string.settings_network_allowAngelThump), angelthump)
      ToggleRow(tr(R.string.settings_network_allowTwitch), twitch.value, toggle(twitch, listOf(twitchId, twitchSecret)))
      TextRow(
        tr(R.string.settings_network_twitchId),
        twitchId,
        tr(R.string.settings_network_twitchIdPlaceholder),
        twitch.value,
      )
      TextRow(
        tr(R.string.settings_network_twitchSecret),
        twitchSecret,
        tr(R.string.settings_network_twitchSecretPlaceholder),
        twitch.value,
        keyboard = KeyboardType.Password,
      )
      ToggleRow(tr(R.string.settings_network_allowYouTube), youtube.value, toggle(youtube, listOf(youtubeKey)))
      TextRow(
        tr(R.string.settings_network_youTubeKey),
        youtubeKey,
        tr(R.string.settings_network_youTubeKeyPlaceholder),
        youtube.value,
        keyboard = KeyboardType.Password,
      )
      ToggleRow(tr(R.string.settings_network_allowSwarm), swarm)
      Buttons {
        Button(tr(R.string.settings_network_update), !form.busy) {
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
            settings.leave(visit, Page.EditNetwork(network.id))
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
      val visit = LocalVisit.current
      ImageRow(tr(R.string.settings_form_image), icon) { context, uri ->
        readPicture(context, uri, MAX_NETWORK_ICON_BYTES)
      }
      Buttons {
        Button(tr(R.string.settings_network_updateIcon), !form.busy) {
          form.submit {
            val req = UpdateServerConfigRequest(network.id, config.copy(icon = icon.value))
            settings.frontend.networks.updateServerConfig(req, IMAGE_TIMEOUT)
            settings.leave(visit, Page.EditNetwork(network.id))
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
  val act = { what: Phrase, f: suspend () -> Unit ->
    task.run(what) {
      f()
      peers.reload()
    }
  }
  val wide = LocalWide.current
  TablePage(
    tr(R.string.settings_networkPeers_heading),
    settings.back(page),
    peers,
    task,
    listOfNotNull(
      TableColumn(R.string.settings_form_name),
      TableColumn(R.string.settings_networkPeers_createdAt).takeIf { wide },
      TableColumn(R.string.settings_networkPeers_banned, 0.6f),
    ),
    id = { it.id },
    menu = { peer ->
      val name = peer.alias
      listOf(
        MenuItem(if (peer.is_banned) R.string.settings_networkPeers_unban else R.string.settings_networkPeers_ban) {
          act(
            Phrase(
              if (peer.is_banned) R.string.settings_networkPeers_unbanError
              else R.string.settings_networkPeers_banError,
              "name" to name,
            )
          ) {
            api.togglePeerBan(TogglePeerBanRequest(peer.id, !peer.is_banned))
          }
        },
        MenuItem(R.string.settings_networkPeers_grantInvitation) {
          act(Phrase(R.string.settings_networkPeers_grantInvitationError, "name" to name)) {
            api.grantPeerInvitation(GrantPeerInvitationRequest(peer.id, 1))
          }
        },
        MenuItem(R.string.settings_networkPeers_resetCooldown) {
          act(Phrase(R.string.settings_networkPeers_resetCooldownError, "name" to name)) {
            api.resetPeerRenameCooldown(ResetPeerRenameCooldownRequest(peer.id))
          }
        },
        MenuItem(R.string.common_delete) {
          act(Phrase(R.string.settings_networkPeers_deleteError, "name" to name)) {
            api.deletePeer(DeletePeerRequest(peer.id))
          }
        },
      )
    },
  ) {
    listOfNotNull(
      it.alias,
      formatTime(it.created_at).takeIf { wide },
      if (it.is_banned) tr(R.string.common_yes) else tr(R.string.common_no),
    )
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
    tr(R.string.settings_networkAliases_heading),
    settings.back(page),
    reservations,
    task,
    listOf(TableColumn(R.string.settings_form_name), TableColumn(R.string.settings_networkAliases_state)),
    id = { it.id },
    menu = { reservation ->
      if (reservation.peer_key.size > 0) emptyList()
      else
        listOf(
          MenuItem(R.string.settings_networkAliases_resetCooldown) {
            task.run(Phrase(R.string.settings_networkAliases_resetCooldownError, "name" to reservation.alias)) {
              api.resetAliasReservationCooldown(ResetAliasReservationCooldownRequest(reservation.id))
              reservations.reload()
            }
          }
        )
    },
  ) {
    val free = it.reserved_until < System.currentTimeMillis() / 1000
    listOf(
      it.alias,
      if (it.peer_key.size > 0) tr(R.string.settings_networkAliases_active)
      else if (free) tr(R.string.settings_networkAliases_free) else tr(R.string.settings_networkAliases_onCooldown),
    )
  }
}

@Composable
internal fun NetworkInvitePage(settings: Settings, page: Page.NetworkInvite) {
  val visit = LocalVisit.current
  val context = LocalContext.current
  val toasts = LocalToasts.current
  val form = remember { Form(settings.scope) }
  val server = remember { form.field(0L) }
  val servers = loaded { settings.frontend.bootstrap.listClients().bootstrap_clients }
  PageColumn(tr(R.string.settings_network_createInvite), settings.back(page)) {
    FormGroup(form) {
      servers.error?.let { InputError(it) }
      val options = servers.value.orEmpty().mapNotNull { c -> c.websocket_options?.let { c.id to it.url } }
      SelectRow(
        tr(R.string.settings_network_inviteBootstrap),
        server,
        options,
        tr(R.string.settings_network_inviteBootstrapPlaceholder),
        loading = servers.loading,
      )
      Buttons {
        Button(tr(R.string.settings_network_createInvite), !form.busy) {
          form.submit {
            val res = settings.frontend.networks.createInvitation(CreateInvitationRequest(page.id, server.value))
            val code = res.invitation.required().encodeByteString().base64().trimEnd('=')
            copySecret(context, toasts, code, R.string.settings_network_inviteCopied)
            settings.leave(visit, Page.Networks)
          }
        }
      }
    }
  }
}
