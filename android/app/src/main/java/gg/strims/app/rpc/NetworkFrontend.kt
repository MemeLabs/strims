// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import com.squareup.wire.Message
import com.squareup.wire.ProtoAdapter
import gg.strims.network.v1.CreateNetworkFromInvitationRequest
import gg.strims.network.v1.CreateNetworkFromInvitationResponse
import gg.strims.network.v1.CreateServerRequest
import gg.strims.network.v1.CreateServerResponse
import gg.strims.network.v1.GetUIConfigRequest
import gg.strims.network.v1.GetUIConfigResponse
import gg.strims.network.v1.UpdateDisplayOrderRequest
import gg.strims.network.v1.UpdateDisplayOrderResponse
import gg.strims.network.v1.WatchNetworksRequest
import gg.strims.network.v1.WatchNetworksResponse
import gg.strims.network.v1.directory.FrontendWatchAssetBundlesRequest
import gg.strims.network.v1.directory.FrontendWatchAssetBundlesResponse
import kotlinx.coroutines.flow.Flow

/** The profile's networks. */
class NetworkFrontend(private val rpc: RpcClient) {
  private suspend fun <T : Message<T, *>> call(name: String, req: Message<*, *>, adapter: ProtoAdapter<T>): T =
    rpc.unary("strims.network.v1.NetworkFrontend.$name", req, adapter)

  suspend fun getUIConfig(): GetUIConfigResponse =
    call("GetUIConfig", GetUIConfigRequest(), GetUIConfigResponse.ADAPTER)

  suspend fun updateDisplayOrder(req: UpdateDisplayOrderRequest): UpdateDisplayOrderResponse =
    call("UpdateDisplayOrder", req, UpdateDisplayOrderResponse.ADAPTER)

  suspend fun createServer(req: CreateServerRequest): CreateServerResponse =
    call("CreateServer", req, CreateServerResponse.ADAPTER)

  suspend fun createNetworkFromInvitation(
    req: CreateNetworkFromInvitationRequest
  ): CreateNetworkFromInvitationResponse =
    call("CreateNetworkFromInvitation", req, CreateNetworkFromInvitationResponse.ADAPTER)

  fun watch(): Flow<WatchNetworksResponse> =
    rpc.stream(
      "strims.network.v1.NetworkFrontend.Watch",
      WatchNetworksRequest(),
      WatchNetworksResponse.ADAPTER,
    )

  fun watchAssetBundles(): Flow<FrontendWatchAssetBundlesResponse> =
    rpc.stream(
      "strims.network.v1.directory.DirectoryFrontend.WatchAssetBundles",
      FrontendWatchAssetBundlesRequest(),
      FrontendWatchAssetBundlesResponse.ADAPTER,
    )
}
