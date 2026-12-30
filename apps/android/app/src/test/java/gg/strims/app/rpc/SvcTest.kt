// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import java.io.File
import java.net.ServerSocket
import java.net.Socket
import org.junit.After
import org.junit.Assume.assumeNotNull
import org.junit.Before

/** Tests against a real strims-svc, the binary STRIMS_SVC names. */
abstract class SvcTest {
  private val nodes = mutableListOf<Process>()
  protected var port = 0
    private set

  /** More of the first node's flags. */
  protected open val flags = emptyArray<String>()

  @Before
  fun start() {
    port = startNode(*flags)
  }

  /** Starts another node, as each runs one profile, and gives its port. */
  protected fun startNode(vararg args: String): Int {
    val bin = System.getenv("STRIMS_SVC")
    assumeNotNull(bin)
    val port = ServerSocket(0).use { it.localPort }
    val node =
      ProcessBuilder(bin, "--db-memory", "--server", "api=127.0.0.1:$port", "--serve", "api=api", *args)
        .redirectErrorStream(true)
        .redirectOutput(File("/dev/null"))
        .start()
    nodes += node
    awaitPort(port)
    check(node.isAlive) { "strims-svc exited" }
    return port
  }

  protected fun awaitPort(port: Int) {
    val deadline = System.nanoTime() + 10_000_000_000
    while (runCatching { Socket("127.0.0.1", port).close() }.isFailure) {
      check(System.nanoTime() < deadline) { "nothing listens on port $port" }
      Thread.sleep(50)
    }
  }

  @After
  fun stop() = nodes.forEach { it.destroy() }

  protected fun connect(port: Int = this.port) = Frontend(RpcClient("ws://127.0.0.1:$port/api"))
}
