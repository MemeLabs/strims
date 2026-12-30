// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.Invitation
import gg.strims.network.v1.InvitationV0
import gg.strims.network.v1.Network
import gg.strims.network.v1.NetworkEvent
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.type.Image
import java.io.IOException
import java.net.URI
import okio.ByteString
import okio.ByteString.Companion.decodeBase64

/** A network the profile is in, which its root certificate names. */
data class JoinedNetwork(val id: Long, val key: ByteString, val name: String, val peerCount: Int)

data class NetworksState(
  val networks: Map<Long, JoinedNetwork> = emptyMap(),
  val icons: Map<Long, Image> = emptyMap(),
  val order: List<Long> = emptyList(),
  /** The network whose directory shows, else every network's does. */
  val selected: Long? = null,
  /** The key of the network last selected, which is selected again when it comes back. */
  val wanted: ByteString? = null,
) {
  /** As the profile ordered them, then the rest by id. */
  val ordered: List<JoinedNetwork> by lazy {
    val rank = order.withIndex().associate { (i, id) -> id to i }
    networks.values.sortedWith(
      compareBy<JoinedNetwork> { rank[it.id] ?: Int.MAX_VALUE }.thenBy { it.id.toULong() }
    )
  }

  /** The display order with the network at [from] moved to [to]. */
  fun moved(from: Int, to: Int): List<Long> {
    val ids = ordered.map { it.id }.toMutableList()
    // One may have gone while another was dragged.
    if (from in ids.indices) ids.add(to.coerceAtMost(ids.lastIndex), ids.removeAt(from))
    return ids
  }

  fun select(id: Long?): NetworksState = copy(selected = id, wanted = networks[id]?.key)

  /** The networks after a watch's [event], all but its display order. */
  fun fold(event: NetworkEvent): NetworksState {
    val start = event.network_start
    val stop = event.network_stop
    val count = event.network_peer_count_update
    val update = event.network_update
    return when {
      start != null -> put(start.network, start.peer_count)
      update != null -> networks[update.id]?.let { put(update, it.peerCount) } ?: this
      stop != null ->
        copy(
          networks = networks - stop.network_id,
          icons = icons - stop.network_id,
          selected = selected.takeIf { it != stop.network_id },
        )
      count != null -> {
        val network = networks[count.network_id] ?: return this
        copy(networks = networks + (network.id to network.copy(peerCount = count.peer_count)))
      }
      else -> this
    }
  }

  private fun put(network: Network?, peerCount: Int): NetworksState {
    val root = network?.root() ?: return this
    val next = copy(networks = networks + (network.id to JoinedNetwork(network.id, root.key, root.subject, peerCount)))
    // One just joined may be selected before the watch tells of it.
    return if (selected == network.id || selected == null && wanted == root.key) next.select(network.id) else next
  }
}

/** The certificate that names the network. */
fun Network.root(): CertificateBody? = certificate?.chain()?.first()

/** The chain's certificates' bodies, root first. */
private fun Certificate.chain(): List<CertificateBody> =
  generateSequence(this) { it.parent }.map { CertificateBody.ADAPTER.decode(it.body) }.toList().asReversed()

/** How much of a name of a stranger's choosing is shown. */
const val MAX_SHOWN_NAME = 256
private const val MAX_SERVERS = 100

/** An invitation to a network: whose it is, who sent it, and the servers it's reached through. */
class Invite private constructor(private val invitation: InvitationV0, chain: List<CertificateBody>) {
  val networkKey: ByteString = chain.first().key
  val networkName: String = chain.first().subject.take(MAX_SHOWN_NAME)
  val inviter: String = chain[1].subject.take(MAX_SHOWN_NAME)
  val servers: List<BootstrapClient> = invitation.bootstrap_clients

  /** The invitation with only [servers], to accept. */
  fun encode(servers: List<BootstrapClient>): ByteString =
    Invitation(version = 0, data_ = invitation.copy(bootstrap_clients = servers).encodeByteString())
      .encodeByteString()

  companion object {
    /** The invitation in an invite string, which may be wrapped; null if there is none. */
    fun parse(text: String): Invite? {
      val bytes = text.filterNot(Char::isWhitespace).decodeBase64() ?: return null
      return try {
        of(Invitation.ADAPTER.decode(bytes))
      } catch (_: IOException) {
        null
      }
    }

    /** What [invitation] says; null if it can't be read. */
    fun of(invitation: Invitation): Invite? {
      return try {
        if (invitation.version != 0) return null
        val v0 = InvitationV0.ADAPTER.decode(invitation.data_)
        val chain = v0.certificate?.chain().orEmpty()
        if (chain.size < 2 || v0.bootstrap_clients.size > MAX_SERVERS) null else Invite(v0, chain)
      } catch (_: IOException) {
        null
      }
    }
  }
}

/** The host a bootstrap server is known by. */
fun BootstrapClient.host(): String {
  val url = websocket_options?.url.orEmpty()
  // What comes before an @ is not the host.
  return runCatching { URI(url).authority }.getOrNull()?.substringAfterLast('@') ?: url
}
