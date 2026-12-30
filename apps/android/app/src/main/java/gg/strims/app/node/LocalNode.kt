// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.node

import android.content.Context
import android.os.Build
import android.util.Log
import gg.strims.app.BuildConfig
import gg.strims.app.Phrase
import gg.strims.app.PhraseException
import gg.strims.app.R
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import okio.ByteString
import okio.ByteString.Companion.toByteString

/**
 * This device's own node, whose profiles are in [store]; a store takes one node at a time. It starts when connected to.
 */
class LocalNode(private val store: File) {
  private val starting = Mutex()
  private var node: Node? = null
  private var maxUpload: ULong? = null

  suspend fun connect(): RpcClient =
    withContext(Dispatchers.IO) {
      starting.withLock {
        try {
          node?.let { running ->
            try {
              return@withLock client(running)
            } catch (_: NodeException.Stopped) {
              running.close()
              node = null
            }
          }
          store.parentFile?.mkdirs()
          setLogger("info", LogcatLogger)
          client(
            Node.start(store.path, Build.MODEL.orEmpty(), insecureLinks = BuildConfig.DEBUG).also {
              node = it
              it.setMaxUpload(maxUpload)
            }
          )
        } catch (e: NodeException) {
          throw IOException(e.message, e)
        } catch (_: LinkageError) {
          // The app has no build of the node for the device's processor.
          throw PhraseException(Phrase(R.string.landing_noLocalNode))
        }
      }
    }

  /** Caps the node's upload while its [network] is metered, whatever the profile's settings allow. */
  suspend fun setNetwork(network: DeviceNetwork) =
    withContext(Dispatchers.IO) {
      starting.withLock {
        maxUpload = if (network.metered) METERED_UPLOAD else null
        try {
          node?.setMaxUpload(maxUpload)
        } catch (_: NodeException.Stopped) {
          // The next starts with it.
        }
      }
    }

  /** Stops the node; returns once its store is closed. */
  suspend fun stop() =
    withContext(Dispatchers.IO) {
      starting.withLock {
        node?.use { it.stop() }
        node = null
      }
    }

  private fun client(node: Node): RpcClient {
    val connection = node.connect()
    return RpcClient { NodeTransport(connection, it) }
  }

  companion object {
    /** In bytes per second: 180 MB an hour at most. */
    val METERED_UPLOAD = 50_000uL

    private var instance: LocalNode? = null

    /** The app's, which outlives its activities. */
    @Synchronized
    fun get(context: Context) =
      instance ?: LocalNode(File(context.noBackupFilesDir, "node.redb")).also { instance = it }
  }
}

private object LogcatLogger : Logger {
  override fun log(level: LogLevel, line: String) {
    val priority =
      when (level) {
        LogLevel.ERROR -> Log.ERROR
        LogLevel.WARN -> Log.WARN
        LogLevel.INFO -> Log.INFO
        LogLevel.DEBUG -> Log.DEBUG
        LogLevel.TRACE -> Log.VERBOSE
      }
    Log.println(priority, "strims", line)
  }
}

private class NodeTransport(private val connection: NodeConnection, listener: Transport.Listener) : Transport {
  private val scope = CoroutineScope(Dispatchers.IO)

  init {
    scope.launch {
      listener.onOpen()
      while (true) {
        val bytes =
          try {
            connection.receive()
          } catch (e: CancellationException) {
            throw e
          } catch (_: IllegalStateException) {
            // It was closed here, on another thread.
            return@launch
          }
        listener.onBytes((bytes ?: break).toByteString())
      }
      listener.onEnd(IOException("the node stopped"))
    }
  }

  override fun send(bytes: ByteString) {
    try {
      connection.send(bytes.toByteArray())
    } catch (_: NodeException.Closed) {
      // The end is received.
    } catch (_: IllegalStateException) {
      // It was closed here, on another thread.
    } catch (e: NodeException) {
      throw IOException(e.message, e)
    }
  }

  override fun close() {
    scope.cancel()
    connection.close()
  }
}
