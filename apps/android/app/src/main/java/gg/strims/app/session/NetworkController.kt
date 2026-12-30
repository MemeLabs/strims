// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.rpc.Frontend
import gg.strims.network.v1.CreateNetworkFromInvitationRequest
import gg.strims.network.v1.CreateServerRequest
import gg.strims.network.v1.UpdateDisplayOrderRequest
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.type.Image
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import okio.ByteString

interface NetworkActions {
  /** Shows a network's directory, or with null every network's. */
  fun select(id: Long?) {}

  fun move(from: Int, to: Int) {}

  /** Creates a network and gives its id. */
  suspend fun create(name: String, icon: Image?): Long = 0

  /** Joins the network [invite] is to, through [servers], and gives its id. */
  suspend fun join(invite: Invite, servers: List<BootstrapClient>, alias: String): Long = 0
}

/** The profile's networks, over the node's frontend. The one whose key is [wanted] is selected once it's there. */
class NetworkController(private val scope: CoroutineScope, wanted: ByteString? = null) : NetworkActions {
  private val mutableState = MutableStateFlow(NetworksState(wanted = wanted))
  val state: StateFlow<NetworksState> = mutableState

  private var frontend: Frontend? = null
  private var savedOrder = emptyList<Long>()
  private val saving = Mutex()
  private val unsaved = AtomicInteger()

  /** Follows the profile's networks, until cancelled. */
  suspend fun run(frontend: Frontend) {
    this.frontend = frontend
    try {
      coroutineScope {
        launch {
          // Without it, the next move would save an order that lacks this one.
          while (true) {
            try {
              onOrder(frontend.networks.getUIConfig().config?.network_display_order.orEmpty())
              break
            } catch (_: TimeoutCancellationException) {}
          }
        }
        launch {
          frontend.networks.watch().collect { res ->
            val event = res.event ?: return@collect
            event.ui_config_update?.let { onOrder(it.network_display_order) }
            mutableState.update { it.fold(event) }
          }
        }
        launch {
          frontend.directory.watchAssetBundles().collect { res ->
            val icon = res.asset_bundle?.icon?.takeIf { it.data_.size > 0 }
            mutableState.update {
              it.copy(icons = if (icon == null) it.icons - res.network_id else it.icons + (res.network_id to icon))
            }
          }
        }
      }
      awaitCancellation()
    } finally {
      this.frontend = null
      savedOrder = emptyList()
      mutableState.update { NetworksState(wanted = it.wanted) }
    }
  }

  // An order that comes back while a later one is being saved is stale.
  private fun onOrder(order: List<Long>) {
    savedOrder = order
    if (unsaved.get() == 0) mutableState.update { it.copy(order = order) }
  }

  override fun select(id: Long?) = mutableState.update { it.select(id) }

  override fun move(from: Int, to: Int) {
    val frontend = frontend ?: return
    if (from == to) return
    unsaved.incrementAndGet()
    mutableState.update { it.copy(order = it.moved(from, to)) }
    scope.launch {
      var saved = false
      try {
        saving.withLock { frontend.networks.updateDisplayOrder(UpdateDisplayOrderRequest(state.value.order)) }
        saved = true
      } catch (_: IOException) {} catch (_: TimeoutCancellationException) {} finally {
        if (unsaved.decrementAndGet() == 0 && !saved) mutableState.update { it.copy(order = savedOrder) }
      }
    }
  }

  override suspend fun create(name: String, icon: Image?): Long =
    networks().createServer(CreateServerRequest(name = name, icon = icon)).network?.id
      ?: throw IOException("the node returned no network")

  override suspend fun join(invite: Invite, servers: List<BootstrapClient>, alias: String): Long {
    val req = CreateNetworkFromInvitationRequest(alias = alias, invitation_bytes = invite.encode(servers))
    return networks().createNetworkFromInvitation(req).network?.id
      ?: throw IOException("the node returned no network")
  }

  private fun networks() = frontend?.networks ?: throw IOException("connection closed")
}
