// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.node

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkAddress
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.system.OsConstants
import android.util.Log
import gg.strims.vnic.v1.SetWebRTCListenRequest
import gg.strims.vnic.v1.WebRTCFrontendClient
import java.io.IOException
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.withContext

/** The network the device's traffic takes. [id] tells it from others with the same addresses. */
data class DeviceNetwork(val id: Long, val addresses: List<DeviceAddress>, val metered: Boolean)

data class DeviceAddress(val ip: InetAddress, val temporary: Boolean = false, val deprecated: Boolean = false)

/** The device's network as it changes; null while it has none. */
fun deviceNetworks(context: Context): Flow<DeviceNetwork?> =
  callbackFlow {
      val manager = context.getSystemService(ConnectivityManager::class.java)
      val callback =
        object : ConnectivityManager.NetworkCallback() {
          private var links: Pair<Network, LinkProperties>? = null
          private var capabilities: Pair<Network, NetworkCapabilities>? = null

          override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            links = network to properties
            update()
          }

          override fun onCapabilitiesChanged(network: Network, changed: NetworkCapabilities) {
            capabilities = network to changed
            update()
          }

          override fun onLost(network: Network) {
            trySend(null)
          }

          private fun update() {
            val (network, properties) = links ?: return
            val (of, can) = capabilities ?: return
            if (network != of) return
            val metered = !can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            trySend(DeviceNetwork(network.networkHandle, properties.linkAddresses.map(::deviceAddress), metered))
          }
        }
      manager.registerDefaultNetworkCallback(callback)
      awaitClose { manager.unregisterNetworkCallback(callback) }
    }
    .conflate()
    .distinctUntilChanged()

private fun deviceAddress(link: LinkAddress) =
  DeviceAddress(
    link.address,
    temporary = link.flags and OsConstants.IFA_F_TEMPORARY != 0,
    deprecated = link.flags and OsConstants.IFA_F_DEPRECATED != 0,
  )

/**
 * The addresses to take WebRTC links on: one of each family that peers can reach, one of [current] while the network
 * has it, as a change ends the links on it.
 */
fun listenAddresses(addresses: List<DeviceAddress>, current: Set<InetAddress>): List<InetAddress> =
  listOf(
      addresses.filter { it.ip is Inet4Address && !it.ip.isLoopbackAddress && !it.ip.isLinkLocalAddress },
      // Global unicast, 2000::/3.
      addresses.filter { it.ip is Inet6Address && it.ip.address[0].toInt() and 0xe0 == 0x20 },
    )
    .mapNotNull { family ->
      family.minWithOrNull(compareBy({ it.ip !in current }, { it.deprecated }, { !it.temporary }))?.ip
    }

/** Keeps the node that [webRtc] is of listening for WebRTC links on the device's network, until cancelled. */
suspend fun followNetworks(networks: Flow<DeviceNetwork?>, webRtc: WebRTCFrontendClient) {
  var network: Long? = null
  var sockets = emptyMap<InetAddress, String>()
  networks.filterNotNull().collectLatest { next ->
    // The sockets of another network are of no use, even at the same address.
    val kept = if (next.id == network) sockets else emptyMap()
    val wanted = listenAddresses(next.addresses, kept.keys)
    if (wanted.isEmpty() || next.id == network && wanted.toSet() == kept.keys) return@collectLatest
    while (true) {
      try {
        // The node finishes a change it has begun, and refuses another meanwhile.
        withContext(NonCancellable) {
          val res = webRtc.setListen(SetWebRTCListenRequest(wanted.map { kept[it] ?: socket(it) }, close_links = true))
          sockets = res.sockets.filter { !it.draining }.associate { host(it.address) to it.address }
          network = next.id
        }
        return@collectLatest
      } catch (e: IOException) {
        Log.w("strims", "listening for WebRTC: ${e.message}")
      } catch (_: TimeoutCancellationException) {
        Log.w("strims", "listening for WebRTC: timed out")
      }
      delay(RETRY)
    }
  }
}

private fun host(address: String): InetAddress =
  InetAddress.getByName(address.substringBeforeLast(':').removeSurrounding("[", "]"))

/** [ip] with port 0, which binds a new socket. */
private fun socket(ip: InetAddress): String {
  val host = ip.hostAddress!!.substringBefore('%')
  return if (ip is Inet6Address) "[$host]:0" else "$host:0"
}

/** A new IPv6 address can't be bound until the device has checked that no other has it. */
private val RETRY = 2.seconds
