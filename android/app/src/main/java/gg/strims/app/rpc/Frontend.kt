// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignInResponse
import gg.strims.auth.v1.SignUpRequest
import gg.strims.auth.v1.SignUpResponse
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import gg.strims.network.v1.directory.FrontendWatchListingsResponse
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.Flow

/** The frontend API's methods the app calls. */
class Frontend(private val rpc: RpcClient) : AutoCloseable by rpc {
  // Deriving a password's key takes longer than a call's default timeout.
  suspend fun signIn(req: SignInRequest): SignInResponse =
    rpc.unary("strims.auth.v1.AuthFrontend.SignIn", req, SignInResponse.ADAPTER, 60.seconds)

  suspend fun signUp(req: SignUpRequest): SignUpResponse =
    rpc.unary("strims.auth.v1.AuthFrontend.SignUp", req, SignUpResponse.ADAPTER, 60.seconds)

  fun watchListings(req: FrontendWatchListingsRequest): Flow<FrontendWatchListingsResponse> =
    rpc.stream(
      "strims.network.v1.directory.DirectoryFrontend.WatchListings",
      req,
      FrontendWatchListingsResponse.ADAPTER,
    )
}
