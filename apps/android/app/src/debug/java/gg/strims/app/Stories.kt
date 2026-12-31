// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.media3.common.text.Cue
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.player.CaptionKind
import gg.strims.app.player.CastDevice
import gg.strims.app.player.CastState
import gg.strims.app.player.PlayerState
import gg.strims.app.player.Rendition
import gg.strims.app.session.DirectoryItem
import gg.strims.app.session.Invite
import gg.strims.app.session.JoinedNetwork
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworksState
import gg.strims.app.session.parseEmbed
import gg.strims.app.ui.AddNetworkDialog
import gg.strims.app.ui.AddNetworkPage
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.LinkedProfileList
import gg.strims.app.ui.Loading
import gg.strims.app.ui.MainLayout
import gg.strims.app.ui.NetworkNav
import gg.strims.app.ui.PlayerMenu
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.StreamActions
import gg.strims.app.ui.chat.ChatPane
import gg.strims.app.ui.chat.ChatPanels
import gg.strims.app.ui.chat.MenuTab
import gg.strims.auth.v1.LinkedProfile
import gg.strims.network.v1.Invitation
import gg.strims.network.v1.InvitationV0
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.type.Image
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString

/** Each screen with fixed data, by name. */
val stories: Map<String, @Composable () -> Unit> =
  mapOf<String, @Composable () -> Unit>(
    "login" to { LandingPage { ProfileForm("Log in", "Create profile", {}, {}) } },
    "login_validation" to
      { LandingPage { ProfileForm("Log in", "Create profile", {}, {}, initiallySubmitted = true) } },
    "login_profiles" to
      {
        LandingPage {
          LinkedProfileList(
            listOf(
              LinkedProfile(1, "test_user"),
              LinkedProfile(2, "jbpratt", "wss://strims.gg"),
              LinkedProfile(3, "a_very_long_name_20c", "wss://next.strims.gg"),
            ),
            {}, {}, {},
          )
        }
      },
    "loading" to { Loading() },
    "directory" to { Main(PlayerState(), DrawerState()) },
    "network" to { Main(PlayerState(), DrawerState(), networks = networks().copy(selected = 2)) },
    "search" to { Main(PlayerState(), DrawerState(), search = "") },
    "search_results" to { Main(PlayerState(), DrawerState(), search = "d") },
    "search_embed" to { Main(PlayerState(), DrawerState(), search = "https://www.twitch.tv/somechannel") },
    "network_create" to { AddNetwork(AddNetworkPage.Create) },
    "network_code" to { AddNetwork(AddNetworkPage.Code) },
    "network_accept" to { AddNetwork(AddNetworkPage.Accept(invite)) },
    "player" to { Main(PlayerState(source = listings[0], playing = true), DrawerState(open = true), true) },
    "player_buffering" to { Main(PlayerState(source = listings[0]), DrawerState(open = true)) },
    "player_quality" to { Main(watching, DrawerState(open = true), menu = PlayerMenu.Quality) },
    "player_captions" to
      {
        val cues = listOf(Cue.Builder().setText("Subtitles show\nover the video").build())
        Main(watching.copy(captions = CaptionKind.Subtitles, cues = cues), DrawerState(open = true), true)
      },
    "player_devices" to { Main(watching, DrawerState(open = true), menu = PlayerMenu.Devices) },
    "player_casting" to
      {
        val cast = CastState(device = "Living Room TV", casting = "magnet:?xt=main")
        val item = listings[0].item.copy(listing = Listing(media = Listing.Media(swarm_uri = "magnet:?xt=main")))
        val source = listings[0].copy(item = item)
        Main(PlayerState(source, cast = cast), DrawerState(open = true), true)
      },
    "player_cast_error" to
      {
        val error = Phrase(R.string.player_castUnreachable, "host" to "127.0.0.1:8082")
        Main(watching.copy(castError = error), DrawerState(open = true), true)
      },
    "player_failed" to
      {
        Main(
          PlayerState(source = listings[0], failure = Phrase(R.string.player_noDecoder)),
          DrawerState(open = true),
          true,
        )
      },
    "embed" to { Embedded("https://www.twitch.tv/videos/1960356700?t=2m5s") },
    "embed_unknown" to { Embedded(null) },
    // Too long a name for the service to answer.
    "embed_refused" to
      { Embedded(Embed(Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE, "x".repeat(40_000))) },
    "chat" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory()) },
    "chat_rooms" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = ChatPanels(rooms = true)) },
    "chat_settings" to
      {
        val panels = ChatPanels(rooms = true, tab = MenuTab.Settings)
        Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = panels)
      },
    "chat_dots" to { Main(PlayerState(), DrawerState(open = true), chat = chatStory(USER_PRESENCE_INDICATOR_DOT)) },
    "chat_arrays" to
      { Main(PlayerState(), DrawerState(open = true), chat = chatStory(USER_PRESENCE_INDICATOR_ARRAY)) },
    "chat_emotes" to
      { Main(PlayerState(), DrawerState(open = true), chat = chatStory(), panels = ChatPanels(emotes = true)) },
    "chat_modifiers" to { Main(PlayerState(), DrawerState(open = true), chat = modifierStory()) },
    *sessionStories.toList().toTypedArray(),
    *shellStories.toList().toTypedArray(),
    *roomsStories.toList().toTypedArray(),
    *settingsStories,
    *formStories,
    *playerStories.toList().toTypedArray(),
  )

@Composable
internal fun Main(
  state: PlayerState,
  drawer: DrawerState,
  controls: Boolean = false,
  chat: ChatState = ChatState(),
  panels: ChatPanels = ChatPanels(),
  networks: NetworksState = networks(),
  search: String? = null,
  menu: PlayerMenu? = null,
) =
  MainLayout(
    listings,
    null,
    state,
    {},
    {},
    {},
    object : StreamActions {},
    {},
    nav = { NetworkNav(networks, {}, { _, _ -> }, {}, it) },
    network = networks.selected,
    onHome = {},
    chat = { d, modifier -> ChatPane(chat, storyRooms, NoChatActions, d, modifier, panels) },
    drawer = remember { drawer },
    controlsVisible = controls,
    playerMenu = menu,
    initialSearch = search,
  )

@Composable
private fun Embedded(url: String?) = Embedded(url?.let(::parseEmbed) ?: Embed())

@Composable
private fun Embedded(embed: Embed) {
  val item = remember { DirectoryItem(Network(), NetworkListingsItem(listing = Listing(embed = embed))) }
  Main(PlayerState(source = item), DrawerState(open = true))
}

@Composable
private fun AddNetwork(page: AddNetworkPage) {
  Main(PlayerState(), DrawerState())
  AddNetworkDialog("test_user", NetworksState(), object : NetworkActions {}, {}, page)
}

@Composable
private fun networks(): NetworksState {
  val assets = LocalContext.current.assets
  return remember {
    val names = listOf("streams", "Strims", "Comfy Corner", "Late Night", "Retro Games", "Big One")
    val peers = listOf(1, 12, 0, 0, 128, 1200)
    val icons = mapOf(1 to "Kappa", 3 to "Kappa", 4 to "PepeLaugh")
    NetworksState(
      names.indices.associate { i -> i + 1L to JoinedNetwork(i + 1L, "$i".encodeUtf8(), names[i], peers[i]) },
      icons.entries.associate { (i, emote) ->
        i + 1L to Image(data_ = assets.open("static/$emote.png").use { it.readBytes() }.toByteString())
      },
    )
  }
}

private val invite: Invite = run {
  val root = Certificate(CertificateBody(key = "key".encodeUtf8(), subject = "Retro Games").encodeByteString())
  val peer = Certificate(CertificateBody(subject = "jbpratt").encodeByteString(), parent = root)
  val servers = listOf(BootstrapClient(websocket_options = BootstrapClientWebSocketOptions("wss://strims.gg/key")))
  val v0 = InvitationV0(certificate = Certificate(parent = peer), bootstrap_clients = servers)
  Invite.parse(Invitation(data_ = v0.encodeByteString()).encodeByteString().base64())!!
}

private object NoChatActions : ChatActions

private val renditions =
  listOf(
    Rendition("magnet:?xt=main", "", "avc1.640028", 1920, 1080, 60.0, main = true),
    Rendition("magnet:?xt=hevc", "", "hvc1.1.6.L123.B0", 1920, 1080, 60.0),
    Rendition("magnet:?xt=720", "", "avc1.64001f", 1280, 720, 60.0),
    Rendition("magnet:?xt=480", "", "avc1.64001e", 854, 480, 30.0),
  )

internal val watching: PlayerState
  get() =
    PlayerState(
      listings[0],
      playing = true,
      qualities = renditions,
      quality = "720",
      captionKinds = CaptionKind.entries,
      cast = CastState(listOf(CastDevice("1", "Bedroom speaker"), CastDevice("2", "Living Room TV"))),
    )

private val listings =
  listOf(
      listing(1, "watchw.me", "windowsmoviehouse", 5, 49),
      listing(2, "First Stream on AngelThump!", "harkdan", 0, 42),
      listing(3, "TSM Buddha - Long Buddha - NoPixel 3.0", "buddha", 19_400, 7),
    )
    .map { DirectoryItem(if (it.id == 2L) Network(id = 2, name = "Strims") else Network(id = 1, name = "streams"), it) }

private fun listing(id: Long, title: String, channel: String, viewers: Long, users: Int) =
  NetworkListingsItem(
    id = id,
    snippet = ListingSnippet(title = title, channel_name = channel, user_count = viewers),
    user_count = users,
  )
