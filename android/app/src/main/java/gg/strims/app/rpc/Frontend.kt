// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignInResponse
import gg.strims.auth.v1.SignUpRequest
import gg.strims.auth.v1.SignUpResponse
import gg.strims.network.v1.directory.FrontendJoinRequest
import gg.strims.network.v1.directory.FrontendJoinResponse
import gg.strims.network.v1.directory.FrontendPartRequest
import gg.strims.network.v1.directory.FrontendPartResponse
import gg.strims.network.v1.directory.FrontendPublishRequest
import gg.strims.network.v1.directory.FrontendPublishResponse
import gg.strims.network.v1.directory.FrontendUnpublishRequest
import gg.strims.network.v1.directory.FrontendUnpublishResponse
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import gg.strims.network.v1.directory.FrontendWatchListingsResponse
import gg.strims.video.v1.HLSEgressOpenStreamRequest
import gg.strims.video.v1.HLSEgressOpenStreamResponse
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.Flow

/** The frontend API's methods the app calls. */
class Frontend(private val rpc: RpcClient) : AutoCloseable by rpc {
  val chat = ChatFrontend(rpc)
  val networks = NetworkFrontend(rpc)

  // Deriving a password's key takes longer than a call's default timeout.
  suspend fun signIn(req: SignInRequest): SignInResponse =
    rpc.unary("strims.auth.v1.AuthFrontend.SignIn", req, SignInResponse.ADAPTER, 60.seconds)

  suspend fun signUp(req: SignUpRequest): SignUpResponse =
    rpc.unary("strims.auth.v1.AuthFrontend.SignUp", req, SignUpResponse.ADAPTER, 60.seconds)

  /** Counts the profile among the listing's viewers until [part]. */
  suspend fun join(req: FrontendJoinRequest): FrontendJoinResponse =
    rpc.unary("strims.network.v1.directory.DirectoryFrontend.Join", req, FrontendJoinResponse.ADAPTER)

  suspend fun part(req: FrontendPartRequest): FrontendPartResponse =
    rpc.unary("strims.network.v1.directory.DirectoryFrontend.Part", req, FrontendPartResponse.ADAPTER)

  /** Lists a stream, with the profile among its viewers, until [unpublish]. */
  suspend fun publish(req: FrontendPublishRequest): FrontendPublishResponse =
    rpc.unary("strims.network.v1.directory.DirectoryFrontend.Publish", req, FrontendPublishResponse.ADAPTER)

  suspend fun unpublish(req: FrontendUnpublishRequest): FrontendUnpublishResponse =
    rpc.unary("strims.network.v1.directory.DirectoryFrontend.Unpublish", req, FrontendUnpublishResponse.ADAPTER)

  /** Serves a stream over HLS, until nothing has fetched it for a minute. */
  suspend fun openHls(req: HLSEgressOpenStreamRequest): HLSEgressOpenStreamResponse =
    rpc.unary(
      "strims.video.v1.HLSEgress.OpenStream",
      req,
      HLSEgressOpenStreamResponse.ADAPTER,
      15.seconds,
    )

  fun watchListings(req: FrontendWatchListingsRequest): Flow<FrontendWatchListingsResponse> =
    rpc.stream(
      "strims.network.v1.directory.DirectoryFrontend.WatchListings",
      req,
      FrontendWatchListingsResponse.ADAPTER,
    )
}
