// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import gg.strims.network.v1.invite.GetInvitationRequest
import gg.strims.network.v1.invite.InviteLinkClient
import java.io.IOException
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okio.ByteString

/** Asks the link's server, and no other, for the invitation it stands for. */
suspend fun Link.Invite.lookUp(): Invite {
  val url = server.newBuilder().encodedPath("/api/invite").query(null).fragment(null).build()
  return RpcClient { HttpTransport(url, it) }.use { rpc ->
    val invitation = InviteLinkClient(rpc).getInvitation(GetInvitationRequest(code)).invitation
    invitation?.let(Invite::of) ?: throw IOException("the server has no such invitation")
  }
}

/** One call, sent as an HTTP request and answered by its response. */
private class HttpTransport(private val url: HttpUrl, private val listener: Transport.Listener) : Transport {
  private var call: Call? = null

  init {
    listener.onOpen()
  }

  override fun send(bytes: ByteString) {
    // What follows the call is its cancellation, which closing does.
    if (call != null) return
    val body = bytes.toRequestBody("application/protobuf".toMediaType())
    val call = http.newCall(Request.Builder().url(url).post(body).build())
    this.call = call
    call.enqueue(
      object : Callback {
        override fun onFailure(call: Call, e: IOException) = listener.onEnd(e)

        override fun onResponse(call: Call, response: Response) =
          try {
            response.use {
              if (!it.isSuccessful) throw IOException("the server answered ${it.code}")
              val source = it.body.source()
              if (source.request(MAX_BYTES + 1)) throw IOException("the answer is too large")
              listener.onBytes(source.readByteString())
            }
            listener.onEnd(IOException("the server didn't answer the call"))
          } catch (e: IOException) {
            listener.onEnd(e)
          }
      }
    )
  }

  override fun close() {
    call?.cancel()
  }

  private companion object {
    const val MAX_BYTES = 1L shl 20

    // Only the server the user agreed to is asked.
    val http: OkHttpClient by lazy {
      RpcClient.defaultHttp.newBuilder().followRedirects(false).build()
    }
  }
}
