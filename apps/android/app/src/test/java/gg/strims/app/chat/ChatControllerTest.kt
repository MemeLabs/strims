// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.RpcException
import gg.strims.app.rpc.SIGN_IN_TIMEOUT
import gg.strims.app.rpc.SvcTest
import gg.strims.app.rpc.Transport
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.CreateServerRequest as CreateNetworkRequest
import gg.strims.ppspp.proto.CreateEmoteRequest
import gg.strims.ppspp.proto.CreateServerRequest
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.ListWhispersRequest
import gg.strims.ppspp.proto.Room
import gg.strims.type.CertificateBody
import java.io.File
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okio.ByteString
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatControllerTest : SvcTest() {
  private suspend fun ChatController.await(f: (ChatState) -> Boolean): ChatState =
    withTimeout(20.seconds) { state.first(f) }

  @Test
  fun aRoomTakesMessagesAndCommands() = runBlocking {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    connect().use { frontend ->
      val profile = frontend.auth.signUp(SignUpRequest(name = "tester", password = "hunter2"), SIGN_IN_TIMEOUT).profile!!
      val room = createRoom(frontend)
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
      val unknown = Phrase(R.string.chat_unknownCommand, "command" to "nonsense")
      assertEquals(unknown, chat.await { it.activeThread!!.notice != null }.activeThread!!.notice)
      chat.send(topic, "/ignore nobody")
      chat.await { it.activeThread!!.notice.let { n -> n != null && n != unknown } }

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

      // The node has no thread for someone until the first whisper.
      val stranger = "stranger".encodeUtf8()
      chat.openWhispers(stranger, room.networkKey, "stranger")
      assertThrows(RpcException::class.java) {
        runBlocking { frontend.chat.listWhispers(ListWhispersRequest(stranger)) }
      }
      assertNull(chat.state.value.activeThread!!.notice)
      chat.close(Topic(Topic.Type.Whisper, stranger))

      // A failure says whom it was about, in the thread, or apart when none is open.
      fun failure(phrase: Phrase?) = ((phrase as? Phrase.Message)?.args?.get("what"))
      chat.dismissNotice(topic)
      chat.setTag(topic, "nobody", stranger, "red")
      val untagged = chat.await { it.activeThread!!.notice != null }.activeThread!!.notice
      assertEquals(Phrase(R.string.chat_user_tagError, "name" to "nobody"), failure(untagged))

      chat.close(topic)
      assertTrue(chat.state.value.topics.isEmpty())
      val apart = CompletableDeferred<Phrase>()
      chat.onFailure = apart::complete
      chat.deleteWhispers(stranger)
      val undeleted = withTimeout(20.seconds) { apart.await() }
      assertEquals(Phrase(R.string.chat_whispers_deleteError, "name" to ""), failure(undeleted))
      chat.openRoom(room)
      chat.await { it.activeThread?.open == true }
    }
    scope.cancel()
  }

  @Test
  fun `a call that ends with the session says nothing to the next`() = runBlocking {
    val mute =
      RpcClient { listener ->
        listener.onOpen()
        object : Transport {
          override fun send(bytes: ByteString) {}

          override fun close() {}
        }
      }
    val chat = ChatController(CoroutineScope(Dispatchers.Unconfined))
    val failures = mutableListOf<Phrase>()
    chat.onFailure = failures::add
    Frontend(mute).use { frontend ->
      val run = launch(Dispatchers.Unconfined) { chat.run(frontend, null) }
      chat.deleteWhispers("stranger".encodeUtf8())
      run.cancelAndJoin()
    }
    assertEquals(emptyList<Phrase>(), failures)
  }

  private suspend fun createRoom(frontend: Frontend): RoomListing {
    val network =
      frontend.networks.createServer(CreateNetworkRequest(name = "streams")).network!!
    val key = CertificateBody.ADAPTER.decode(network.certificate!!.parent!!.body).key
    val server =
      frontend.chatServers
        .createServer(CreateServerRequest(network_key = key, room = Room(name = "lobby")))
        .server!!
    val image = File("../../../src/devtools/mocks/chat/emotes/static/Kappa.png").readBytes().toByteString()
    frontend.chatServers.createEmote(
      CreateEmoteRequest(
        server_id = server.id,
        name = "Kappa",
        images = listOf(EmoteImage(image, EmoteFileType.FILE_TYPE_PNG, 128, 94, EmoteScale.EMOTE_SCALE_4X)),
        enable = true,
      ),
    )
    return RoomListing(network.id, "streams", key, server.key!!.public_, "lobby", 0)
  }
}
