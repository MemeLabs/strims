// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.SvcTest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.CreateInvitationRequest
import gg.strims.network.v1.CreateInvitationResponse
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.network.v1.bootstrap.CreateBootstrapClientRequest
import gg.strims.network.v1.bootstrap.CreateBootstrapClientResponse
import gg.strims.type.Image
import gg.strims.type.ImageType
import java.io.File
import java.io.IOException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class NetworkControllerTest : SvcTest() {
  private suspend fun NetworkController.await(f: (NetworksState) -> Boolean): NetworksState =
    withTimeout(20.seconds) { state.first(f) }

  @Test
  fun networksAreCreatedOrderedAndJoinedByInvite() = runBlocking {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val rpc = client()
    val alice = Frontend(rpc)
    alice.signUp(SignUpRequest(name = "alice", password = "hunter2"))
    val networks = NetworkController(scope)
    val run = scope.launch { networks.run(alice) }

    val png = File("../../src/devtools/mocks/chat/emotes/static/Kappa.png").readBytes().toByteString()
    // Until the controller follows the frontend, calls are refused.
    val ids = withTimeout(20.seconds) {
      while (runCatching { networks.create("one", Image(ImageType.IMAGE_TYPE_PNG, 94, 128, png)) }.isFailure) delay(20)
      networks.await { it.networks.size == 1 }
      networks.create("two", null)
      networks.create("three", null)
      networks.await { it.networks.size == 3 }.ordered.map { it.id }
    }
    val one = networks.state.value.networks.values.single { it.name == "one" }.id
    assertEquals(png, networks.await { one in it.icons }.icons[one]?.data_)

    // Moves made before the last is saved build on each other.
    repeat(9) { networks.move(0, 2) }
    networks.move(0, 1)
    val moved = listOf(ids[1], ids[0], ids[2])
    assertEquals(moved, networks.state.value.ordered.map { it.id })
    withTimeout(20.seconds) {
      while (alice.networks.getUIConfig().config?.network_display_order != moved) delay(20)
    }
    val other = NetworkController(scope)
    val second = scope.launch { other.run(alice) }
    other.await { s -> s.networks.size == 3 && s.ordered.map { it.id } == moved }
    second.cancel()

    val server =
      rpc
        .unary(
          "strims.network.v1.bootstrap.BootstrapFrontend.CreateClient",
          CreateBootstrapClientRequest(websocket_options = BootstrapClientWebSocketOptions("ws://127.0.0.1:9/key")),
          CreateBootstrapClientResponse.ADAPTER,
        )
        .bootstrap_client!!
    val invitation =
      rpc
        .unary(
          "strims.network.v1.NetworkFrontend.CreateInvitation",
          CreateInvitationRequest(network_id = one, bootstrap_client_id = server.id),
          CreateInvitationResponse.ADAPTER,
        )
        .invitation!!
    val invite = Invite.parse(invitation.encodeByteString().base64())!!
    assertEquals("one" to "alice", invite.networkName to invite.inviter)
    assertEquals(listOf("127.0.0.1:9"), invite.servers.map { it.host() })

    connect(startNode()).use { bob ->
      bob.signUp(SignUpRequest(name = "bob", password = "hunter2"))
      val joined = NetworkController(scope)
      assertThrows(IOException::class.java) { runBlocking { joined.join(invite, emptyList(), "bob") } }
      scope.launch { joined.run(bob) }
      withTimeout(20.seconds) {
        while (runCatching { joined.join(invite, invite.servers, "bobby") }.isFailure) delay(20)
      }
      val network = joined.await { it.networks.size == 1 }.networks.values.single()
      assertEquals("one" to invite.networkKey, network.name to network.key)
      joined.select(network.id)
      assertEquals(network.id, joined.state.value.selected)
    }

    run.cancel()
    alice.close()
    scope.cancel()
  }
}
