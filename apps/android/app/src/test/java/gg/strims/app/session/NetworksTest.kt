// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.ui.dragTarget
import gg.strims.network.v1.Invitation
import gg.strims.network.v1.InvitationV0
import gg.strims.network.v1.Network
import gg.strims.network.v1.NetworkEvent
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.type.Image
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NetworksTest {
  private fun certificate(vararg subjects: String): Certificate =
    subjects.fold(null as Certificate?) { parent, name ->
      Certificate(CertificateBody(key = name.encodeUtf8(), subject = name).encodeByteString(), parent = parent)
    }!!

  private fun start(id: Long, name: String, peers: Int = 0) =
    NetworkEvent(
      network_start = NetworkEvent.NetworkStart(Network(id = id, certificate = certificate(name, "me")), peers)
    )

  private fun NetworksState.names() = ordered.map { it.name }

  @Test
  fun aWatchsEventsKeepTheNetworks() {
    var s = listOf(start(1, "a"), start(2, "b", 3)).fold(NetworksState(), NetworksState::fold)
    s = s.copy(selected = 1, icons = mapOf(1L to Image()))
    s = s.fold(NetworkEvent(network_peer_count_update = NetworkEvent.NetworkPeerCountUpdate(2, 7)))
    s = s.fold(NetworkEvent(network_update = Network(id = 2, certificate = certificate("b", "renamed"))))
    assertEquals(JoinedNetwork(2, "b".encodeUtf8(), "b", 7), s.networks[2])
    s = s.fold(NetworkEvent(network_stop = NetworkEvent.NetworkStop(1)))
    assertEquals(listOf("b"), s.names())
    assertNull(s.selected)
    assertEquals(emptyMap<Long, Image>(), s.icons)
  }

  @Test
  fun theNetworkLastSelectedIsSelectedWhenItComesBack() {
    val stop = NetworkEvent(network_stop = NetworkEvent.NetworkStop(1))
    var s = NetworksState(wanted = "a".encodeUtf8()).fold(start(2, "b"))
    assertNull(s.selected)
    s = s.fold(start(1, "a"))
    assertEquals(1L, s.selected)
    s = s.fold(stop).fold(start(1, "a"))
    assertEquals(1L, s.selected)
    s = s.select(null).fold(stop).fold(start(1, "a"))
    assertNull(s.selected)
    // One just joined may be selected before it's known.
    s = s.select(3).fold(start(3, "c"))
    assertEquals(3L to "c".encodeUtf8(), s.selected to s.wanted)
  }

  @Test
  fun networksTheOrderLacksComeLast() {
    val s = listOf(start(-1, "last"), start(3, "c"), start(1, "a"), start(2, "b")).fold(NetworksState(), NetworksState::fold)
    assertEquals(listOf("a", "b", "c", "last"), s.names())
    val ordered = s.copy(order = listOf(9, 3, 2))
    assertEquals(listOf("c", "b", "a", "last"), ordered.names())
    assertEquals(listOf(2L, 1L, 3L, -1L), ordered.moved(0, 2))
    assertEquals(listOf(-1L, 3L, 2L, 1L), ordered.moved(3, 0))
    assertEquals(listOf(2L, 1L, -1L, 3L), ordered.moved(0, 9))
    assertEquals(listOf(3L, 2L, 1L, -1L), ordered.moved(4, 0))
  }

  @Test
  fun aServersHostIsNotWhatItsAddressPutsBeforeIt() {
    fun host(url: String) = BootstrapClient(websocket_options = BootstrapClientWebSocketOptions(url)).host()
    assertEquals("example.com:8080", host("wss://example.com:8080/key"))
    assertEquals("evil.example", host("wss://strims.gg:443@evil.example/key"))
  }

  @Test
  fun aDragEndsOnTheNearestSlot() {
    assertEquals(1, dragTarget(1, 0.4f, 4))
    assertEquals(3, dragTarget(1, 1.6f, 4))
    assertEquals(3, dragTarget(1, 9f, 4))
    assertEquals(0, dragTarget(1, -9f, 4))
  }

  @Test
  fun anInviteStringIsReadWrappedAndUnpadded() {
    val servers =
      listOf("wss://strims.gg/key", "ws://10.0.0.1:8080/key").map {
        BootstrapClient(websocket_options = BootstrapClientWebSocketOptions(it))
      }
    val v0 = InvitationV0(certificate = certificate("net", "alice", "invite"), bootstrap_clients = servers)
    val code = Invitation(data_ = v0.encodeByteString()).encodeByteString().base64().trimEnd('=')
    val invite = Invite.parse(" " + code.chunked(20).joinToString("\n") + "\n")!!
    assertEquals("net", invite.networkName)
    assertEquals("alice", invite.inviter)
    assertEquals(listOf("strims.gg", "10.0.0.1:8080"), invite.servers.map { it.host() })

    val accepted = Invite.parse(invite.encode(servers.take(1)).base64())!!
    assertEquals(servers.take(1), accepted.servers)
    assertEquals(invite.networkKey, accepted.networkKey)

    val later = Invitation(version = 1, data_ = v0.encodeByteString()).encodeByteString().base64()
    val long = InvitationV0(certificate = certificate("n".repeat(100_000), "a".repeat(100_000), "invite"))
    val named = Invite.of(Invitation(data_ = long.encodeByteString()))!!
    assertEquals(MAX_SHOWN_NAME to MAX_SHOWN_NAME, named.networkName.length to named.inviter.length)
    assertNull(Invite.of(Invitation(data_ = v0.copy(bootstrap_clients = List(10_000) { servers[0] }).encodeByteString())))
    for (bad in listOf("", "not an invitation!", "aGVsbG8", code.take(40), later)) assertNull(bad, Invite.parse(bad))
  }
}
