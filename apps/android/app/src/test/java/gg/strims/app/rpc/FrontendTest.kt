// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class FrontendTest : SvcTest() {
  @Test
  fun signsUpThenInAndWatchesListings() = runBlocking {
    connect().use {
      val res = it.auth.signUp(SignUpRequest(name = "tester", password = "hunter2"), SIGN_IN_TIMEOUT)
      assertEquals("tester", res.profile?.name)
    }
    connect().use {
      val password = SignInRequest.Password(name = "tester", password = "hunter2")
      assertEquals("tester", it.auth.signIn(SignInRequest(password = password), SIGN_IN_TIMEOUT).profile?.name)
      // A profile in no network may have nothing to send; the call must not fail.
      withTimeoutOrNull(2.seconds) { it.directory.watchListings(FrontendWatchListingsRequest()).firstOrNull() }
    }
    Unit
  }

  @Test
  fun aWrongPasswordIsAnRpcError() {
    connect().use {
      runBlocking { it.auth.signUp(SignUpRequest(name = "tester", password = "hunter2"), SIGN_IN_TIMEOUT) }
    }
    connect().use {
      val password = SignInRequest.Password(name = "tester", password = "wrong")
      assertThrows(RpcException::class.java) {
        runBlocking { it.auth.signIn(SignInRequest(password = password), SIGN_IN_TIMEOUT) }
      }
    }
  }

  @Test
  fun aNodeWhosePortIsTakenStartsOnOthers() {
    ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { taken ->
      var starts = 0
      val port = startNode {
        val more = if (starts++ == 0) taken.localPort else freePort()
        arrayOf("--server", "links=127.0.0.1:$more", "--serve", "links=links")
      }
      connect(port).use { }
      assertEquals(2, starts)
    }
    val why = assertThrows(IllegalStateException::class.java) { startNode { arrayOf("--no-such-flag") } }
    assertTrue("${why.message}", "no-such-flag" in why.message!!)
  }
}
