// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.SvcTest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.CreateServerRequest as CreateNetworkRequest
import gg.strims.network.v1.CreateServerResponse as CreateNetworkResponse
import gg.strims.ppspp.proto.CreateEmoteRequest
import gg.strims.ppspp.proto.CreateEmoteResponse
import gg.strims.ppspp.proto.CreateServerRequest
import gg.strims.ppspp.proto.CreateServerResponse
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.Room
import gg.strims.type.CertificateBody
import java.io.File
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatControllerTest : SvcTest() {
  private suspend fun ChatController.await(f: (ChatState) -> Boolean): ChatState =
    withTimeout(20.seconds) { state.first(f) }

  @Test
  fun aRoomTakesMessagesAndCommands() = runBlocking {
    val rpc = client()
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    Frontend(rpc).use { frontend ->
      val profile = frontend.signUp(SignUpRequest(name = "tester", password = "hunter2")).profile!!
      val room = createRoom(rpc)
      val chat = ChatController(scope)
      scope.launch { chat.run(frontend, profile.key?.public_) }
      chat.await { it.self != null }
      chat.setShown(true)

      chat.openRoom(room)
      val open = chat.await { s -> s.activeThread?.let { it.open && "Kappa" in it.assets.emotes } == true }
      assertEquals("lobby", open.activeThread?.label)
      val topic = open.active!!
      chat.await { "tester" in it.activeThread!!.users.values }

      chat.send(topic, "hello tester Kappa")
      val said = chat.await { it.activeThread!!.messages.size == 1 }
      val message = said.activeThread!!.messages[0].message
      assertEquals(said.self, message.peer_key)
      assertEquals("Kappa", message.entities?.emotes?.single()?.name)
      assertEquals(said.self, message.entities?.nicks?.single()?.peer_key)
      assertEquals(0, said.activeThread!!.unread)

      chat.setShown(false)
      chat.send(topic, "/me waves")
      val waved = chat.await { it.activeThread!!.messages.size == 2 }.activeThread!!
      assertNotNull(waved.messages[1].message.entities?.self_message)
      assertEquals(1, waved.unread)

      chat.send(topic, "/maxlines 5")
      chat.await { it.config.ui.max_lines == 5 }
      chat.send(topic, "/nonsense")
      assertTrue("/nonsense" in chat.await { it.activeThread!!.notice != null }.activeThread!!.notice!!)
      chat.send(topic, "/ignore nobody")
      chat.await { it.activeThread!!.notice.let { n -> n != null && "/nonsense" !in n } }

      // Each change builds on the last, saved or not, and the node keeps them all.
      repeat(20) { i ->
        chat.configure { it.copy(custom_highlight = it.custom_highlight + "word$i", show_time = !it.show_time) }
      }
      assertEquals(20, chat.state.value.config.ui.custom_highlight.size)
      val kept =
        withTimeout(20.seconds) {
          frontend.chat.watchUIConfig().first { it.ui_config?.custom_highlight?.size == 20 }.ui_config!!
        }
      assertEquals(5, kept.max_lines)

      // What the node refuses is undone.
      chat.dismissNotice(topic)
      chat.configure { it.copy(custom_highlight = listOf("x".repeat(5 shl 20))) }
      chat.await { it.activeThread!!.notice != null }
      chat.await { it.config.ui.custom_highlight == kept.custom_highlight }

      chat.close(topic)
      assertTrue(chat.state.value.topics.isEmpty())
      chat.openRoom(room)
      chat.await { it.activeThread?.open == true }
    }
    scope.cancel()
  }

  private suspend fun createRoom(rpc: RpcClient): RoomListing {
    val network =
      rpc
        .unary(
          "strims.network.v1.NetworkFrontend.CreateServer",
          CreateNetworkRequest(name = "streams"),
          CreateNetworkResponse.ADAPTER,
        )
        .network!!
    val key = CertificateBody.ADAPTER.decode(network.certificate!!.parent!!.body).key
    val server =
      rpc
        .unary(
          "strims.chat.v1.ChatServerFrontend.CreateServer",
          CreateServerRequest(network_key = key, room = Room(name = "lobby")),
          CreateServerResponse.ADAPTER,
        )
        .server!!
    val image = File("../../src/devtools/mocks/chat/emotes/static/Kappa.png").readBytes().toByteString()
    rpc.unary(
      "strims.chat.v1.ChatServerFrontend.CreateEmote",
      CreateEmoteRequest(
        server_id = server.id,
        name = "Kappa",
        images = listOf(EmoteImage(image, EmoteFileType.FILE_TYPE_PNG, 128, 94, EmoteScale.EMOTE_SCALE_4X)),
        enable = true,
      ),
      CreateEmoteResponse.ADAPTER,
    )
    return RoomListing(network.id, "streams", key, server.key!!.public_, "lobby", 0)
  }
}
