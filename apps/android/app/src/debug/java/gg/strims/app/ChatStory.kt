// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.graphics.BitmapFactory
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatMessage
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.EmojiSet
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.RoomListing
import gg.strims.app.chat.Topic
import gg.strims.network.v1.directory.Listing
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString

private val self = "jbpratt".encodeUtf8()
private val room = Topic(Topic.Type.Room, "room".encodeUtf8())

val storyRooms =
  listOf("test chat server 2", "test server").map {
    RoomListing(1, "Test Network", "network".encodeUtf8(), it.encodeUtf8(), it, 0)
  }

private val lines =
  listOf(
    "widdlez" to "soadsoap i doubt he'd run republican",
    "widdlez" to "soadsoap hes probably just COPIUM ing about amazon union efforts anyway PepeLaugh",
    "soadsoap" to "widdlez he ain't running as a dem that's for sure",
    "soadsoap" to "Yeah probably",
    "biscophan" to "i kinda want cuban to run for a texas goverment seat",
    "KartoffelKopf" to "widdlez doesn't sounds too bad right now but he's only just started so we'll see",
    "biscophan" to "lt gov., gov, maybe comptroller",
    "jbpratt" to "KartoffelKopf DAFUK don't use that word here",
    "widdlez" to "jbpratt https://strims.gg/angelthump/a_very_long_channel_name_that_goes_on_and_on_and_on_past_the_edge",
    "soadsoap" to "ComfyDog",
    "KartoffelKopf" to "\uD83D\uDC4B ComfyDog",
  )

@Composable
fun chatStory(
  indicator: UserPresenceIndicator = UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR
): ChatState {
  val context = LocalContext.current
  val files = context.assets
  return remember {
    // So the emote menu has them at once.
    EmojiSet.load(context)
    val emotes =
      files.list("static").orEmpty().mapIndexed { i, file ->
        val data = files.open("static/$file").use { it.readBytes() }
        val size = BitmapFactory.decodeByteArray(data, 0, data.size)
        val image =
          EmoteImage(
            data.toByteString(),
            EmoteFileType.FILE_TYPE_PNG,
            size.height,
            size.width,
            EmoteScale.EMOTE_SCALE_4X,
          )
        Emote(id = i + 1L, name = file.removeSuffix(".png"), images = listOf(image))
      }
    val names = emotes.map { it.name }.toSet()
    val messages = lines.mapIndexed { i, (nick, body) -> ChatMessage(i.toLong(), message(nick, body, names)) }
    val thread =
      ChatThread(
        room,
        "network".encodeUtf8(),
        "test server",
        open = true,
        messages = messages,
        assets = RoomAssets() + AssetBundle(emotes = emotes),
      )
    val ui = ChatConfig.DEFAULT_UI_CONFIG.copy(user_presence_indicator = indicator)
    ChatState(self = self, config = ChatConfig(ui)).open(thread)
  }
}

private fun message(nick: String, body: String, emotes: Set<String>): Message {
  val words = Regex("\\S+").findAll(body).toList()
  fun MatchResult.bounds() =
    Entities.Bounds(body.codePointCount(0, range.first), body.codePointCount(0, range.last + 1))
  return Message(
    peer_key = nick.encodeUtf8(),
    nick = nick,
    viewed_listing =
      Message.DirectoryRef(listing = Listing(embed = Listing.Embed(id = nick)))
        .takeIf { nick != "soadsoap" },
    body = body,
    entities =
      Entities(
        emotes = words.filter { it.value in emotes }.map { Entities.Emote(it.bounds(), name = it.value) },
        nicks =
          words
            .filter { w -> lines.any { it.first == w.value } }
            .map { Entities.Nick(it.bounds(), it.value, it.value.encodeUtf8()) },
        links = words.filter { "://" in it.value }.map { Entities.Link(it.bounds(), it.value) },
      ),
  )
}
