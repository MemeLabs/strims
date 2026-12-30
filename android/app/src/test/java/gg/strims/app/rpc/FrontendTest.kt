// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import java.io.File
import java.net.ServerSocket
import java.net.Socket
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assume.assumeNotNull
import org.junit.Before
import org.junit.Test

/** The client against a real strims-svc, the binary STRIMS_SVC names. */
class FrontendTest {
  private var svc: Process? = null
  private var port = 0

  @Before
  fun start() {
    val bin = System.getenv("STRIMS_SVC")
    assumeNotNull(bin)
    port = ServerSocket(0).use { it.localPort }
    svc =
      ProcessBuilder(bin, "--db-memory", "--server", "api=127.0.0.1:$port", "--serve", "api=api")
        .redirectErrorStream(true)
        .redirectOutput(File("/dev/null"))
        .start()
    val deadline = System.nanoTime() + 10_000_000_000
    while (runCatching { Socket("127.0.0.1", port).close() }.isFailure) {
      check(System.nanoTime() < deadline) { "strims-svc didn't start" }
      Thread.sleep(50)
    }
  }

  @After
  fun stop() {
    svc?.destroy()
  }

  private fun connect() = Frontend(RpcClient("ws://127.0.0.1:$port/api"))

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
