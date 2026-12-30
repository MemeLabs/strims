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
  private class Node(val process: Process, val output: File)

  private val nodes = mutableListOf<Node>()
  protected var port = 0
    private set

  /** More of the first node's flags, on new ports each time. */
  protected open fun flags() = emptyArray<String>()

  @Before
  fun start() {
    port = startNode(::flags)
  }

  /** Starts another node, as each runs one profile, and gives its port. */
  protected fun startNode(flags: () -> Array<String> = { emptyArray() }): Int {
    val bin = System.getenv("STRIMS_SVC")
    assumeNotNull(bin)
    repeat(START_ATTEMPTS) {
      val port = freePort()
      val output = File.createTempFile("strims-svc", ".log")
      val process =
        ProcessBuilder(bin, "--db-memory", "--server", "api=127.0.0.1:$port", "--serve", "api=api", *flags())
          .redirectErrorStream(true)
          .redirectOutput(output)
          .start()
      val node = Node(process, output)
      nodes += node
      try {
        awaitPort(port)
        return port
      } catch (e: IllegalStateException) {
        // Another process took a port that was free.
        if (process.isAlive || "Address already in use" !in output.readText()) throw e
        nodes -= node
        output.delete()
      }
    }
    error("strims-svc found its ports in use $START_ATTEMPTS times")
  }

  protected fun awaitPort(port: Int) {
    val deadline = System.nanoTime() + 10_000_000_000
    while (true) {
      for (node in nodes) check(node.process.isAlive) { "strims-svc exited: ${node.output.readText()}" }
      if (runCatching { Socket("127.0.0.1", port).close() }.isSuccess) return
      check(System.nanoTime() < deadline) {
        "nothing listens on port $port: ${nodes.map { it.output.readText().takeLast(2_000) }}"
      }
      Thread.sleep(50)
    }
  }

  @After
  fun stop() = nodes.forEach {
    it.process.destroy()
    it.output.delete()
  }

  protected fun connect(port: Int = this.port) = Frontend(RpcClient("ws://127.0.0.1:$port/api"))
}

private const val START_ATTEMPTS = 5

internal fun freePort() = ServerSocket(0).use { it.localPort }
