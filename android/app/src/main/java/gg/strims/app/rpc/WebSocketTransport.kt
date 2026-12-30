// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import java.io.IOException
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString

/** A remote node's API, at a ws:// or wss:// [address]. */
internal class WebSocketTransport(
  address: String,
  listener: Transport.Listener,
  http: OkHttpClient = RpcClient.defaultHttp,
) : Transport {
  private val socket =
    http.newWebSocket(
      Request.Builder().url(address).build(),
      object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) = listener.onOpen()

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) = listener.onBytes(bytes)

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
          webSocket.close(1000, null)
          listener.onEnd(IOException("connection closed"))
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) =
          listener.onEnd(t as? IOException ?: IOException(t))
      },
    )

  override fun send(bytes: ByteString) {
    socket.send(bytes)
  }

  override fun close() {
    socket.close(1000, null)
  }
}
