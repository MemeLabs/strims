// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import com.squareup.wire.Message
import gg.strims.app.rpc.FrameReader
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import gg.strims.app.rpc.writeVarint
import okio.Buffer
import okio.ByteString
import strims.rpc.Call
import strims.rpc.Error

/**
 * A node that gives each method, such as ProfileFrontend.ListDevices, the same answer every time, be it an [Error].
 * [onCall] hears of each call's method and request.
 */
fun fakeNode(answers: Map<String, Message<*, *>>, onCall: (String, ByteString) -> Unit = { _, _ -> }): Frontend =
  Frontend(RpcClient { FakeTransport(answers, onCall, it) })

private class FakeTransport(
  private val answers: Map<String, Message<*, *>>,
  private val onCall: (String, ByteString) -> Unit,
  private val listener: Transport.Listener,
) : Transport {
  private val frames = FrameReader(Int.MAX_VALUE)

  init {
    listener.onOpen()
  }

  override fun send(bytes: ByteString) =
    frames.push(bytes) { frame ->
      val call = Call.ADAPTER.decode(frame)
      if (call.kind == Call.Kind.CALL_KIND_CANCEL) return@push
      val method = call.method.split('.').takeLast(2).joinToString(".")
      onCall(method, call.argument)
      val answer = checkNotNull(answers[method]) { "the story has no answer to $method" }
      val kind = if (answer is Error) Call.Kind.CALL_KIND_ERROR else Call.Kind.CALL_KIND_DEFAULT
      val reply = Call(parent_id = call.id, kind = kind, argument = answer.encodeByteString()).encodeByteString()
      val out = Buffer()
      writeVarint(out, reply.size)
      listener.onBytes(out.write(reply).readByteString())
    }

  override fun close() {}
}
