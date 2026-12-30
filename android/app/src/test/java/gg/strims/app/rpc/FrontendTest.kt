// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class FrontendTest : SvcTest() {
  @Test
  fun signsUpThenInAndWatchesListings() = runBlocking {
    connect().use {
      val res = it.signUp(SignUpRequest(name = "tester", password = "hunter2"))
      assertEquals("tester", res.profile?.name)
    }
    connect().use {
      val password = SignInRequest.Password(name = "tester", password = "hunter2")
      assertEquals("tester", it.signIn(SignInRequest(password = password)).profile?.name)
      // A profile in no network may have nothing to send; the call must not fail.
      withTimeoutOrNull(2.seconds) { it.watchListings(FrontendWatchListingsRequest()).firstOrNull() }
    }
    Unit
  }

  @Test
  fun aWrongPasswordIsAnRpcError() {
    connect().use {
      runBlocking { it.signUp(SignUpRequest(name = "tester", password = "hunter2")) }
    }
    connect().use {
      val password = SignInRequest.Password(name = "tester", password = "wrong")
      assertThrows(RpcException::class.java) {
        runBlocking { it.signIn(SignInRequest(password = password)) }
      }
    }
  }
}
