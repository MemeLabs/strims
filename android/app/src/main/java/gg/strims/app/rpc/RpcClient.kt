// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import com.squareup.wire.Message
import com.squareup.wire.ProtoAdapter
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withTimeout
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.Buffer
import okio.ByteString
import strims.rpc.Call
import strims.rpc.Cancel
import strims.rpc.Error

class RpcException(message: String, val code: Int) : IOException(message)

/** Carries an [RpcClient]'s bytes to a node. */
interface Transport : AutoCloseable {
  /** The Cookie header a remote node knows this client by; its sign-in tokens are good only with it. */
  val cookie: String?
    get() = null

  fun send(bytes: ByteString)

  /** What a transport tells its client, from any thread but one call at a time. */
  interface Listener {
    fun onOpen()

    fun onBytes(bytes: ByteString)

    /** The transport is over. */
    fun onEnd(why: IOException)
  }
}

/** Calls to a node's frontend API over the transport [open] makes. */
class RpcClient(open: (Transport.Listener) -> Transport) : AutoCloseable {
  /** Calls over a WebSocket to the node at [address], with the [cookie] of an earlier client if any. */
  constructor(address: String, cookie: String? = null) : this({ WebSocketTransport(address, cookie, it) })

  private class Pending(val responses: Channel<Call>)

  private val lock = Any()
  private val pending = HashMap<Long, Pending>()
  private var nextId = 0L
  private var failure: IOException? = null
  private val opened = CompletableDeferred<Unit>()
  private val frames = FrameReader(MAX_MESSAGE_BYTES)

  private val transport =
    open(
      object : Transport.Listener {
        override fun onOpen() {
          opened.complete(Unit)
        }

        override fun onBytes(bytes: ByteString) {
          try {
            frames.push(bytes, ::dispatch)
          } catch (e: IOException) {
            close(e)
          }
        }

        override fun onEnd(why: IOException) = fail(why)
      }
    )

  /** The transport's, once a call has been answered. */
  val cookie: String?
    get() = transport.cookie

  /** A call with one response. */
  suspend fun <T : Message<T, *>> unary(
    method: String,
    request: Message<*, *>,
    response: ProtoAdapter<T>,
    timeout: Duration = TIMEOUT,
  ): T = withTimeout(timeout) {
    opened.await()
    val (id, call) = start(method, request)
    var done = false
    try {
      val res = call.responses.receive()
      done = true
      when (res.kind) {
        Call.Kind.CALL_KIND_DEFAULT -> response.decode(res.argument)
        Call.Kind.CALL_KIND_ERROR -> throw toException(res)
        else -> throw IOException("unexpected response ${res.kind}")
      }
    } finally {
      finish(id, cancel = !done)
    }
  }

  /** A call with a stream of responses, cancelled with its collector. */
  fun <T : Message<T, *>> stream(
    method: String,
    request: Message<*, *>,
    response: ProtoAdapter<T>,
  ): Flow<T> = flow {
    opened.await()
    val (id, call) = start(method, request)
    var done = false
    try {
      for (res in call.responses) {
        when (res.kind) {
          Call.Kind.CALL_KIND_DEFAULT -> emit(response.decode(res.argument))
          Call.Kind.CALL_KIND_CLOSE -> {
            done = true
            return@flow
          }
          Call.Kind.CALL_KIND_ERROR -> {
            done = true
            throw toException(res)
          }
          else -> throw IOException("unexpected response ${res.kind}")
        }
      }
    } finally {
      finish(id, cancel = !done)
    }
  }

  override fun close() = close(IOException("connection closed"))

  private fun close(why: IOException) {
    fail(why)
    transport.close()
  }

  private fun start(method: String, request: Message<*, *>): Pair<Long, Pending> {
    val call = Pending(Channel(Channel.UNLIMITED))
    val id = synchronized(lock) {
      failure?.let { throw it }
      (++nextId).also { pending[it] = call }
    }
    send(Call(id = id, method = method, argument = request.encodeByteString()))
    return id to call
  }

  private fun finish(id: Long, cancel: Boolean) {
    val live = synchronized(lock) { pending.remove(id) != null && failure == null }
    if (cancel && live) {
      val callId = synchronized(lock) { ++nextId }
      send(
        Call(
          id = callId,
          parent_id = id,
          method = "CANCEL",
          kind = Call.Kind.CALL_KIND_CANCEL,
          argument = Cancel().encodeByteString(),
        )
      )
    }
  }

  private fun send(call: Call) {
    val bytes = Call.ADAPTER.encode(call)
    val frame = Buffer()
    writeVarint(frame, bytes.size)
    transport.send(frame.write(bytes).readByteString())
  }

  private fun dispatch(frame: ByteString) {
    val call = Call.ADAPTER.decode(frame)
    synchronized(lock) { pending[call.parent_id] }?.responses?.trySend(call)
  }

  private fun fail(e: IOException) {
    val calls = synchronized(lock) {
      if (failure != null) return
      failure = e
      pending.values.toList().also { pending.clear() }
    }
    opened.completeExceptionally(e)
    calls.forEach { it.responses.close(e) }
  }

  private fun toException(res: Call): RpcException {
    val error = Error.ADAPTER.decode(res.argument)
    return RpcException(error.message, error.code)
  }

  companion object {
    /** How long an answer may take unless a call says. */
    val TIMEOUT = 5.seconds

    /** The most a frontend call's message holds: strims-rpc's Config::frontend. */
    private const val MAX_MESSAGE_BYTES = 10 * 1024 * 1024

    val defaultHttp: OkHttpClient by lazy {
      OkHttpClient.Builder().pingInterval(20, TimeUnit.SECONDS).build()
    }
  }
}
