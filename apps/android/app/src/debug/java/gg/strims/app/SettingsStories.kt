// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.res.AssetManager
import android.graphics.BitmapFactory
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import com.squareup.wire.Message
import gg.strims.app.ui.settings.ChatOnLeft
import gg.strims.app.ui.settings.LocalWide
import gg.strims.app.ui.settings.Page
import gg.strims.app.ui.settings.PublishDialog
import gg.strims.app.ui.settings.Settings
import gg.strims.app.ui.settings.SettingsOverlay
import gg.strims.auth.v1.PairingToken
import gg.strims.autoseed.v1.Config as AutoseedConfig
import gg.strims.autoseed.v1.GetConfigResponse as AutoseedConfigResponse
import gg.strims.autoseed.v1.ListRulesResponse
import gg.strims.autoseed.v1.Rule
import gg.strims.debug.v1.Config as DebugConfig
import gg.strims.debug.v1.GetConfigResponse as DebugConfigResponse
import gg.strims.debug.v1.ListMockStreamsResponse
import gg.strims.debug.v1.MockStream
import gg.strims.network.v1.AliasReservation
import gg.strims.network.v1.GetNetworkResponse
import gg.strims.network.v1.ListAliasReservationsResponse
import gg.strims.network.v1.ListNetworksResponse
import gg.strims.network.v1.ListPeersResponse
import gg.strims.network.v1.Network
import gg.strims.network.v1.Peer
import gg.strims.network.v1.ServerConfig
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.network.v1.bootstrap.BootstrapPeer
import gg.strims.network.v1.bootstrap.Config as BootstrapConfig
import gg.strims.network.v1.bootstrap.GetConfigResponse as BootstrapConfigResponse
import gg.strims.network.v1.bootstrap.ListBootstrapClientsResponse
import gg.strims.network.v1.bootstrap.ListBootstrapPeersResponse
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.ListingSnippetImage
import gg.strims.network.v1.directory.ServerConfig as DirectoryConfig
import gg.strims.network.v1.directory.ServerConfig.Integrations
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteContributor
import gg.strims.ppspp.proto.EmoteEffect
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.GetEmoteResponse
import gg.strims.ppspp.proto.GetModifierResponse
import gg.strims.ppspp.proto.GetServerIconResponse
import gg.strims.ppspp.proto.GetServerResponse
import gg.strims.ppspp.proto.ListEmoteLabelsResponse
import gg.strims.ppspp.proto.ListEmotesResponse
import gg.strims.ppspp.proto.ListModifiersResponse
import gg.strims.ppspp.proto.ListServersResponse
import gg.strims.ppspp.proto.ListTagsResponse
import gg.strims.ppspp.proto.Modifier
import gg.strims.ppspp.proto.Room
import gg.strims.ppspp.proto.Server
import gg.strims.ppspp.proto.ServerIcon
import gg.strims.ppspp.proto.StyleSheet
import gg.strims.ppspp.proto.Tag
import gg.strims.profile.v1.Device
import gg.strims.profile.v1.ListDevicesResponse
import gg.strims.profile.v1.Profile
import gg.strims.replication.v1.CreatePairingTokenResponse
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.type.Image
import gg.strims.type.ImageType
import gg.strims.video.v1.HLSEgressConfig
import gg.strims.video.v1.HLSEgressGetConfigResponse
import gg.strims.video.v1.HLSEgressIsSupportedResponse
import gg.strims.video.v1.VideoChannel
import gg.strims.video.v1.VideoChannelGetResponse
import gg.strims.video.v1.VideoChannelListResponse
import gg.strims.video.v1.VideoIngressConfig
import gg.strims.video.v1.VideoIngressGetChannelURLResponse
import gg.strims.video.v1.VideoIngressGetConfigResponse
import gg.strims.video.v1.VideoIngressIsSupportedResponse
import gg.strims.vnic.v1.Config as VnicConfig
import gg.strims.vnic.v1.GetConfigResponse as VnicConfigResponse
import kotlinx.coroutines.delay
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString
import strims.rpc.Error

private const val CHAT = "ChatServerFrontend"

/** The settings' pages, each state over a node with other answers. */
val settingsStories: Array<Pair<String, @Composable () -> Unit>> =
  arrayOf(
    story("devices", Page.Devices),
    story("pairing", Page.PairingToken),
    story("pairing_error", Page.PairingToken, "ReplicationFrontend.CreatePairingToken" to refusal("no pairing now")),
    story("appearance", Page.Appearance),
    story("networks", Page.Networks),
    story("networks_error", Page.Networks, "NetworkFrontend.List" to refusal("the store is locked")),
    "settings_network_publish" to { Publishing() },
    story("network_first", Page.NewNetwork, "NetworkFrontend.List" to ListNetworksResponse()) {
      type("Name", "no")
      type("Alternate Name", "a b")
      press("Create Network")
    },
    story("network_directory_error", Page.NetworkDirectory(1)) {
      press("Allow Twitch embed")
      press("Update Network")
    },
    story("network_peers", Page.NetworkPeers(1)),
    story("network_aliases", Page.NetworkAliases(1)),
    story("bootstrap", Page.Bootstrap),
    story("bootstrap_clients", Page.BootstrapClients),
    story("bootstrap_first", Page.BootstrapClients, "BootstrapFrontend.ListClients" to ListBootstrapClientsResponse()) {
      delay(50)
      type("URL", "strims.gg")
      press("Create Bootstrap")
    },
    story("chat_servers", Page.ChatServers),
    story("chat_servers_empty", Page.ChatServers, "$CHAT.ListServers" to ListServersResponse()),
    story("chat_server", Page.EditChatServer(1)),
    story("chat_icon", Page.ChatServerIcon(1)),
    story("emotes", Page.Emotes(1)),
    story("emotes_error", Page.Emotes(1), "$CHAT.ListEmotes" to refusal("server not found")),
    story("emote", Page.EditEmote(1, 1)),
    story("emote_styles", Page.EditEmote(1, 1)) { scroll(760f) },
    story("emote_empty", Page.NewEmote(1, empty = true)) { press("Create Emote") },
    story("modifiers", Page.Modifiers(1)),
    story("modifier", Page.EditModifier(1, 1)),
    story("modifier_error", Page.EditModifier(1, 1)) {
      type("SCSS", ".this {\n  &:hover {\n    top: \$a;\n  }\n}")
      press("Add Asset")
      press("Update Modifier")
      scroll(560f)
    },
    story("tags", Page.Tags(1)),
    story("tag_error", Page.NewTag(1, empty = true), "$CHAT.CreateTag" to refusal("too many tags")) {
      type("Name", "nsfw")
      type("Color", "#e53935")
      press("Create Tag")
    },
    story("ingress", Page.VideoIngress),
    story("channels", Page.VideoChannels),
    story("channel", Page.EditVideoChannel(1)),
    story("egress_error", Page.VideoEgress) {
      type("Public address", "strims.gg")
      press("Save Changes")
    },
    story("autoseed", Page.Autoseed),
    story("autoseed_rules", Page.AutoseedRules),
    story("autoseed_rule_error", Page.NewAutoseedRule(empty = false)) { press("Create Rule") },
    story("vnic", Page.Vnic),
    story("debug", Page.Debug),
    story("mock_streams", Page.MockStreams) { scroll(400f) },
  )

private fun story(
  name: String,
  page: Page,
  vararg answers: Pair<String, Message<*, *>>,
  act: suspend Hand.() -> Unit = {},
): Pair<String, @Composable () -> Unit> =
  "settings_$name" to
    {
      val frontend = rememberNode(answers.toMap())
      SettingsOverlay(true, frontend, rememberCoroutineScope(), ChatOnLeft(true) {}, {}, page)
      val view = LocalView.current
      LaunchedEffect(Unit) { Hand(view as RootForTest).act() }
    }

@Composable
private fun rememberNode(answers: Map<String, Message<*, *>> = emptyMap()) =
  LocalContext.current.assets.let { assets -> remember { fakeNode(answers(assets) + answers) } }

/** The dialog that a network's menu opens. */
@Composable
private fun Publishing() {
  val frontend = rememberNode()
  val scope = rememberCoroutineScope()
  SettingsOverlay(true, frontend, scope, ChatOnLeft(true) {}, {}, Page.Networks)
  val wide = with(LocalDensity.current) { LocalWindowInfo.current.containerSize.width.toDp() } >= 768.dp
  CompositionLocalProvider(LocalWide provides wide) {
    PublishDialog(remember { Settings(frontend, scope, Page.Networks) }, network(1)) {}
  }
}

/** Works a story's page as a reader would, by what is written on it. */
private class Hand(private val root: RootForTest) {
  suspend fun press(label: String) {
    find(label, SemanticsActions.OnClick).config[SemanticsActions.OnClick].action?.invoke()
  }

  suspend fun type(label: String, text: String) {
    find(label, SemanticsActions.SetText).config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
  }

  /** Scrolls the page down by [y] pixels, once what was pressed shows. */
  suspend fun scroll(y: Float) {
    delay(50)
    find(null, SemanticsActions.ScrollBy).config[SemanticsActions.ScrollBy].action?.invoke(0f, y)
  }

  private suspend fun find(label: String?, action: SemanticsPropertyKey<*>): SemanticsNode {
    repeat(50) {
      nodes(root.semanticsOwner.rootSemanticsNode)
        .firstOrNull { action in it.config && (label == null || it.labels().any { l -> l.equals(label, ignoreCase = true) }) }
        ?.let { return it }
      delay(10)
    }
    error("the story has no $label")
  }

  private fun nodes(node: SemanticsNode): Sequence<SemanticsNode> =
    sequenceOf(node) + node.children.asSequence().flatMap(::nodes)

  private fun SemanticsNode.labels(): List<String> =
    config.getOrElse(SemanticsProperties.ContentDescription) { emptyList() } +
      config.getOrElse(SemanticsProperties.Text) { emptyList() }.map { it.text }
}

private fun refusal(why: String) = Error(why, 0)

/** 2022-05-01 12:00 UTC. */
private const val TIME = 1_651_406_400L
private const val DAY = 86_400L

private val names = listOf("Test Network", "Strims", "Comfy Corner")

private fun key(name: String) = name.encodeUtf8().sha256()

private fun network(i: Int) =
  Network(
    id = i.toLong(),
    alias = "test_user",
    certificate =
      Certificate(
        CertificateBody(key = key("network$i"), subject = names[i - 1], not_after = TIME + i * 30 * DAY).encodeByteString()
      ),
    server_config =
      ServerConfig(
        directory =
          DirectoryConfig(
            integrations =
              Integrations(angelthump = Integrations.AngelThump(true), swarm = Integrations.Swarm(true))
          )
      ),
  )

private val urls = listOf("wss://strims.gg/_bootstrap", "wss://bootstrap.example.org:8082/_bootstrap", "ws://192.168.1.20:8082/_bootstrap")

private val spin =
  """
  .this {
    animation: spin linear 800ms 3;
    background-image: url("RedCard");
  }

  @keyframes spin {
    0% {
      transform: rotate(0deg);
    }
    100% {
      transform: rotate(360deg);
    }
  }
  """
    .trimIndent()

private fun mockStream(i: Int, kbps: Int, interval: Int, timeout: Int, listed: Boolean) =
  MockStream(
    id = i.toLong(),
    network_key = key("network$i"),
    bitrate_kbps = kbps,
    segment_interval_ms = interval,
    timeout_ms = timeout,
    started_at = (TIME + i * 420) * 1_000_000_000,
    segments = 120L * i + 7,
    listing_id = if (listed) 9000L + i else null,
  )

/** What a node with a few of everything answers. */
private fun answers(files: AssetManager): Map<String, Message<*, *>> {
  fun picture(name: String): Image {
    val data = files.open("static/$name.png").use { it.readBytes() }
    val size = BitmapFactory.decodeByteArray(data, 0, data.size)
    return Image(ImageType.IMAGE_TYPE_PNG, size.height, size.width, data.toByteString())
  }
  val networks = names.indices.map { network(it + 1) }
  val clients = urls.mapIndexed { i, url -> BootstrapClient(i + 1L, websocket_options = BootstrapClientWebSocketOptions(url)) }
  val servers =
    names.mapIndexed { i, name -> Server(i + 1L, key("network${i + 1}"), room = Room(if (i == 2) "" else "$name Chat")) }
  val sheet = StyleSheet(spin, spin, listOf(StyleSheet.Asset("RedCard", picture("RedCard"))))
  val emotes =
    listOf("REE" to "pepe", "Kappa" to "twitch", "ComfyCat" to "comfy", "PepoThink" to "pepe").mapIndexed { i, (name, label) ->
      Emote(id = i + 1L, name = name, labels = listOf(label), enable = i != 1)
    }
  val face = picture("REE")
  val emote =
    emotes[0].copy(
      contributor = EmoteContributor("jbpratt", "https://example.com/jbpratt"),
      images =
        listOf(EmoteImage(face.data_, EmoteFileType.FILE_TYPE_PNG, face.height, face.width, EmoteScale.EMOTE_SCALE_2X)),
      effects =
        listOf(
          EmoteEffect(sprite_animation = EmoteEffect.SpriteAnimation(8, 300, 3, loop_forever = true)),
          EmoteEffect(custom_css = EmoteEffect.CustomCSS(sheet)),
          EmoteEffect(default_modifiers = EmoteEffect.DefaultModifiers(listOf("rustle"))),
        ),
    )
  val modifiers =
    listOf(
      Modifier(id = 1, name = "banned", priority = 1, style_sheet = sheet),
      Modifier(id = 2, name = "rustle"),
      Modifier(id = 3, name = "virus", internal_ = true, proc_chance = 0.0001),
    )
  val channels =
    listOf("Any% practice, chill vibes", "Late night lofi").mapIndexed { i, title ->
      VideoChannel(
        id = i + 1L,
        local = VideoChannel.Local(network_key = key("network1")),
        directory_listing_snippet =
          ListingSnippet(
            title = title,
            description = "Grinding the new route. Questions welcome.",
            tags = listOf("speedrun", "games"),
            channel_name = "test_user",
            channel_logo = ListingSnippetImage(image = picture("Kappa")),
            theme_color = 0xff0000,
          ),
      )
    }
  return mapOf(
    "ProfileFrontend.ListDevices" to
      ListDevicesResponse(
        devices =
          listOf(
            Device(id = 0x3f1a9c27d4e8b06, os = "Windows", device = "Chrome 101", last_login = TIME - DAY),
            Device(id = -0x3f1a9c27d4e8b06, os = "iOS", device = "Safari 15", last_login = TIME - 9 * DAY),
          ),
        current_device = Device(id = 1, os = "Android", device = "Pixel 6", last_login = TIME),
      ),
    "ReplicationFrontend.CreatePairingToken" to CreatePairingTokenResponse(PairingToken(profile = Profile(1, "test_user"), networks = networks)),
    "NetworkFrontend.List" to ListNetworksResponse(networks),
    "NetworkFrontend.Get" to GetNetworkResponse(networks[0]),
    "NetworkFrontend.ListPeers" to
      ListPeersResponse(
        listOf("jbpratt", "KartoffelKopf", "biscophan", "a_very_long_name_20c").mapIndexed { i, alias ->
          Peer(id = i + 1L, alias = alias, created_at = TIME - i * 11 * DAY, is_banned = i == 1)
        }
      ),
    "NetworkFrontend.ListAliasReservations" to
      ListAliasReservationsResponse(
        listOf(
          AliasReservation(id = 1, alias = "jbpratt", peer_key = key("jbpratt")),
          AliasReservation(id = 2, alias = "old_name"),
          AliasReservation(id = 3, alias = "given_up", reserved_until = Int.MAX_VALUE.toLong()),
        )
      ),
    "BootstrapFrontend.GetConfig" to BootstrapConfigResponse(BootstrapConfig(true)),
    "BootstrapFrontend.ListClients" to ListBootstrapClientsResponse(clients),
    "BootstrapFrontend.ListPeers" to ListBootstrapPeersResponse(listOf(BootstrapPeer(101, "strims.gg:443"))),
    "$CHAT.ListServers" to ListServersResponse(servers),
    "$CHAT.GetServer" to GetServerResponse(servers[0]),
    "$CHAT.GetServerIcon" to GetServerIconResponse(ServerIcon(1, picture("PepeLaugh"))),
    "$CHAT.ListEmotes" to ListEmotesResponse(emotes),
    "$CHAT.GetEmote" to GetEmoteResponse(emote),
    "$CHAT.ListEmoteLabels" to ListEmoteLabelsResponse(listOf("comfy", "pepe", "twitch")),
    "$CHAT.ListModifiers" to ListModifiersResponse(modifiers),
    "$CHAT.GetModifier" to GetModifierResponse(modifiers[0]),
    "$CHAT.ListTags" to
      ListTagsResponse(listOf("nsfw", "loud", "weeb").mapIndexed { i, name -> Tag(id = i + 1L, name = name) }),
    "VideoIngress.IsSupported" to VideoIngressIsSupportedResponse(true),
    "VideoIngress.GetConfig" to
      VideoIngressGetConfigResponse(VideoIngressConfig(true, "0.0.0.0:1935", "ingress.example.org:1935")),
    "VideoIngress.GetChannelURL" to VideoIngressGetChannelURLResponse(url = "rtmp://ingress.example.org:1935/live"),
    "HLSEgress.IsSupported" to HLSEgressIsSupportedResponse(true),
    "HLSEgress.GetConfig" to HLSEgressGetConfigResponse(HLSEgressConfig(enabled = true)),
    "VideoChannelFrontend.List" to VideoChannelListResponse(channels),
    "VideoChannelFrontend.Get" to VideoChannelGetResponse(channels[0]),
    "AutoseedFrontend.GetConfig" to AutoseedConfigResponse(AutoseedConfig(true)),
    "AutoseedFrontend.ListRules" to
      ListRulesResponse(
        listOf("Film night", "Late night lofi").mapIndexed { i, label ->
          Rule(id = i + 1L, label = label, network_key = key("network1"), swarm_id = key(label).substring(0, 20))
        }
      ),
    "VNICFrontend.GetConfig" to VnicConfigResponse(VnicConfig(12_500_000, 50)),
    "Debug.GetConfig" to DebugConfigResponse(DebugConfig(true, key("network1"))),
    "Debug.ListMockStreams" to
      ListMockStreamsResponse(
        listOf(
          mockStream(1, 6000, 1000, 0, listed = true),
          mockStream(2, 3000, 500, 300_000, listed = false),
          mockStream(3, 800, 1000, 90_000, listed = true),
        )
      ),
  )
}
