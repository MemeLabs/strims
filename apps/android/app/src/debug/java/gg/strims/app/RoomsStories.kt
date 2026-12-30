// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalContext
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.Chatter
import gg.strims.app.chat.EmojiSet
import gg.strims.app.chat.RoomListing
import gg.strims.app.chat.Topic
import gg.strims.app.player.PlayerState
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.MainLayout
import gg.strims.app.ui.StreamActions
import gg.strims.app.ui.chat.ChatPane
import gg.strims.app.ui.chat.ChatPanels
import gg.strims.app.ui.chat.ChatUser
import gg.strims.app.ui.chat.LastTouch
import gg.strims.app.ui.chat.MenuTab
import gg.strims.app.ui.chat.UserMenu
import gg.strims.network.v1.directory.FrontendGetListingResponse
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.ppspp.proto.Message.DirectoryRef
import gg.strims.ppspp.proto.WhisperThread
import gg.strims.type.Image
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString

/** The chat's rooms, people and menus with fixed data, by name. */
val roomsStories: Map<String, @Composable () -> Unit> =
  mapOf(
    "chat_emoji" to { Chat(whisperStory(), ChatPanels(emotes = true)) },
    "chat_emotes_video" to { Chat(chatStory(), ChatPanels(emotes = true), video = true) },
    "chat_rooms_only" to { Chat(ChatState(), ChatPanels()) },
    "chat_whispers" to { Chat(whisperStory(), ChatPanels(rooms = true, tab = MenuTab.Whispers)) },
    "chat_rooms_open" to { Chat(roomStory(20), ChatPanels()) },
    "chat_user" to
      {
        val state = chatStory()
        Chat(state, ChatPanels())
        Box(Modifier.fillMaxSize()) {
          val user = ChatUser("widdlez".encodeUtf8(), "widdlez")
          val touch = remember { LastTouch().apply { at = Offset(40f, 190f) } }
          UserMenu(user, state.activeThread!!, state.config, Directory, touch, { _, _ -> }) {}
        }
      },
  )

private object Directory : ChatActions {
  override suspend fun getListing(ref: DirectoryRef) =
    FrontendGetListingResponse(
      id = 1,
      listing = ref.listing,
      snippet =
        ListingSnippet(
          title = "Legal Legends with a long title",
          channel_name = "Destiny",
          user_count = 3012,
          live = true,
        ),
      user_count = 3012,
    )
}

private val rooms =
  storyRooms +
    RoomListing(
      2,
      "Strims",
      "strims".encodeUtf8(),
      "big".encodeUtf8(),
      "a room with a name too long for one line",
      98_000,
    )

@Composable
private fun Chat(chat: ChatState, panels: ChatPanels, video: Boolean = false) {
  val embed = Listing(embed = Listing.Embed())
  val source = remember { DirectoryItem(Network(), NetworkListingsItem(listing = embed)) }
  MainLayout(
    emptyList(),
    null,
    PlayerState(source = source.takeIf { video }),
    {},
    {},
    {},
    object : StreamActions {},
    {},
    nav = {},
    network = null,
    onHome = {},
    chat = { drawer, modifier -> ChatPane(chat, rooms, Directory, drawer, modifier, panels) },
    drawer = remember { DrawerState(open = true) },
  )
}

@Composable
private fun whisperStory(): ChatState {
  val context = LocalContext.current
  return remember {
    EmojiSet.load(context)
    val peer = "KartoffelKopf".encodeUtf8()
    val state =
      ChatState()
        .open(ChatThread(Topic(Topic.Type.Whisper, peer), "network".encodeUtf8(), "KartoffelKopf", open = true))
    state.copy(
      config = state.config.copy(ui = state.config.ui.copy(emoji_skin_tone = "\uD83C\uDFFD")),
      whispers =
        mapOf(peer to WhisperThread(alias = "KartoffelKopf", unread_count = 3, last_message_time = 1_600_000_000_000)),
      chatters = listOf(Chatter("soadsoap".encodeUtf8(), "soadsoap", "network".encodeUtf8())),
    )
  }
}

/** So many rooms, every other with an icon, a transparent one. */
@Composable
private fun roomStory(count: Int): ChatState {
  val files = LocalContext.current.assets
  return remember {
    val icon = Image(data_ = files.open("static/PepeLaugh.png").use { it.readBytes() }.toByteString())
    (0 until count)
      .fold(ChatState()) { state, i ->
        val topic = Topic(Topic.Type.Room, "$i".encodeUtf8())
        state.open(
          ChatThread(topic, "network".encodeUtf8(), "$i room", icon.takeIf { i % 2 == 1 }, open = true, unread = i * 30)
        )
      }
      .let { it.copy(active = it.topics[1]) }
  }
}
