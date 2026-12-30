// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import gg.strims.app.R
import java.io.Serializable

enum class Section(@param:StringRes val title: Int, val page: Page) {
  Profile(R.string.settings_profile_heading, Page.Profile),
  Appearance(R.string.settings_appearance_heading, Page.Appearance),
  Networks(R.string.settings_network_heading, Page.Networks),
  Bootstraps(R.string.settings_bootstrap_heading, Page.Bootstrap),
  ChatServers(R.string.settings_chat_heading, Page.ChatServers),
  VideoIngress(R.string.settings_videoIngress_heading, Page.VideoIngress),
  VideoEgress(R.string.settings_videoEgress_heading, Page.VideoEgress),
  Autoseed(R.string.settings_autoseed_heading, Page.Autoseed),
  Vnic(R.string.settings_vnic_heading, Page.Vnic),
  Debug(R.string.settings_debug_heading, Page.Debug),
}

/** A page and the one above it, if it isn't its section's first. An `empty` list's page goes on to a new item's. */
sealed class Page(val parent: Page? = null) : Serializable {
  val section: Section
    get() = generateSequence(this) { it.parent }.last().let { top -> Section.entries.first { it.page == top } }

  data object Profile : Page()

  data object PairingToken : Page(Profile)

  data object Devices : Page(Profile)

  data object Appearance : Page()

  data object Networks : Page()

  data object NewNetwork : Page(Networks)

  data object JoinNetwork : Page(Networks)

  data class EditNetwork(val id: Long) : Page(Networks)

  data class NetworkDirectory(val id: Long) : Page(EditNetwork(id))

  data class NetworkIcon(val id: Long) : Page(EditNetwork(id))

  data class NetworkPeers(val id: Long) : Page(EditNetwork(id))

  data class NetworkAliases(val id: Long) : Page(EditNetwork(id))

  data class NetworkInvite(val id: Long) : Page(Networks)

  data object Bootstrap : Page()

  data object BootstrapClients : Page(Bootstrap)

  data class NewBootstrapClient(val empty: Boolean) : Page(if (empty) Bootstrap else BootstrapClients)

  data class EditBootstrapClient(val id: Long) : Page(BootstrapClients)

  data object ChatServers : Page()

  data object NewChatServer : Page(ChatServers)

  data class EditChatServer(val id: Long) : Page(ChatServers)

  data class ChatServerIcon(val server: Long) : Page(EditChatServer(server))

  data class Emotes(val server: Long) : Page(EditChatServer(server))

  data class NewEmote(val server: Long, val empty: Boolean) : Page(if (empty) EditChatServer(server) else Emotes(server))

  data class NewEmotes(val server: Long) : Page(Emotes(server))

  data class EditEmote(val server: Long, val id: Long) : Page(Emotes(server))

  data class Modifiers(val server: Long) : Page(EditChatServer(server))

  data class NewModifier(val server: Long, val empty: Boolean) :
    Page(if (empty) EditChatServer(server) else Modifiers(server))

  data class EditModifier(val server: Long, val id: Long) : Page(Modifiers(server))

  data class Tags(val server: Long) : Page(EditChatServer(server))

  data class NewTag(val server: Long, val empty: Boolean) : Page(if (empty) EditChatServer(server) else Tags(server))

  data class EditTag(val server: Long, val id: Long) : Page(Tags(server))

  data object VideoIngress : Page()

  data object VideoChannels : Page(VideoIngress)

  data class NewVideoChannel(val empty: Boolean) : Page(if (empty) VideoIngress else VideoChannels)

  data class EditVideoChannel(val id: Long) : Page(VideoChannels)

  data object VideoEgress : Page()

  data object Autoseed : Page()

  data object AutoseedRules : Page(Autoseed)

  data class NewAutoseedRule(val empty: Boolean) : Page(if (empty) Autoseed else AutoseedRules)

  data class EditAutoseedRule(val id: Long) : Page(AutoseedRules)

  data object Vnic : Page()

  data object Debug : Page()

  data object MockStreams : Page(Debug)
}

@Composable
internal fun PageContent(settings: Settings, chatOnLeft: ChatOnLeft) =
  when (val page = settings.page) {
    Page.Profile -> ProfilePage(settings)
    Page.PairingToken -> PairingTokenPage(settings)
    Page.Devices -> DevicesPage(settings)
    Page.Appearance -> AppearancePage(chatOnLeft)
    Page.Networks -> NetworksPage(settings)
    Page.NewNetwork -> NewNetworkPage(settings)
    Page.JoinNetwork -> JoinNetworkPage(settings)
    is Page.EditNetwork -> EditNetworkPage(settings, page)
    is Page.NetworkDirectory -> NetworkDirectoryPage(settings, page)
    is Page.NetworkIcon -> NetworkIconPage(settings, page)
    is Page.NetworkPeers -> NetworkPeersPage(settings, page)
    is Page.NetworkAliases -> NetworkAliasesPage(settings, page)
    is Page.NetworkInvite -> NetworkInvitePage(settings, page)
    Page.Bootstrap -> BootstrapPage(settings)
    Page.BootstrapClients -> BootstrapClientsPage(settings)
    is Page.NewBootstrapClient -> NewBootstrapClientPage(settings, page)
    is Page.EditBootstrapClient -> EditBootstrapClientPage(settings, page)
    Page.ChatServers -> ChatServersPage(settings)
    Page.NewChatServer -> NewChatServerPage(settings)
    is Page.EditChatServer -> EditChatServerPage(settings, page)
    is Page.ChatServerIcon -> ChatServerIconPage(settings, page)
    is Page.Emotes -> EmotesPage(settings, page)
    is Page.NewEmote -> NewEmotePage(settings, page)
    is Page.NewEmotes -> NewEmotesPage(settings, page)
    is Page.EditEmote -> EditEmotePage(settings, page)
    is Page.Modifiers -> ModifiersPage(settings, page)
    is Page.NewModifier -> NewModifierPage(settings, page)
    is Page.EditModifier -> EditModifierPage(settings, page)
    is Page.Tags -> TagsPage(settings, page)
    is Page.NewTag -> NewTagPage(settings, page)
    is Page.EditTag -> EditTagPage(settings, page)
    Page.VideoIngress -> VideoIngressPage(settings)
    Page.VideoChannels -> VideoChannelsPage(settings)
    is Page.NewVideoChannel -> NewVideoChannelPage(settings, page)
    is Page.EditVideoChannel -> EditVideoChannelPage(settings, page)
    Page.VideoEgress -> VideoEgressPage(settings)
    Page.Autoseed -> AutoseedPage(settings)
    Page.AutoseedRules -> AutoseedRulesPage(settings)
    is Page.NewAutoseedRule -> NewAutoseedRulePage(settings, page)
    is Page.EditAutoseedRule -> EditAutoseedRulePage(settings, page)
    Page.Vnic -> VnicPage(settings)
    Page.Debug -> DebugPage(settings)
    Page.MockStreams -> MockStreamsPage(settings)
  }
