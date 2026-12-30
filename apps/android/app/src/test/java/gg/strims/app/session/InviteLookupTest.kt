// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import com.sun.net.httpserver.HttpServer
import gg.strims.app.rpc.FrameReader
import gg.strims.app.rpc.writeVarint
import gg.strims.network.v1.Invitation
import gg.strims.network.v1.InvitationV0
import gg.strims.network.v1.invite.GetInvitationRequest
import gg.strims.network.v1.invite.GetInvitationResponse
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import java.io.IOException
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import okio.Buffer
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import strims.rpc.Call

class InviteLookupTest {
  private val asked = CopyOnWriteArrayList<String>()
  private var answer: (Call) -> Pair<Int, ByteString> = { 404 to ByteString.EMPTY }

  private val server =
    HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
      createContext("/") { exchange ->
        asked += "${exchange.requestMethod} ${exchange.requestURI}"
        var call = Call()
        FrameReader(1000).push(exchange.requestBody.readBytes().toByteString()) { call = Call.ADAPTER.decode(it) }
        val (status, body) = answer(call)
        if (status == 307) exchange.responseHeaders.add("Location", "/elsewhere")
        exchange.sendResponseHeaders(status, body.size.toLong())
        exchange.responseBody.use { it.write(body.toByteArray()) }
      }
      start()
    }

  @After fun stop() = server.stop(0)

  private fun lookUp() = runBlocking {
    (parseLink("http://127.0.0.1:${server.address.port}/invite/bhPfc3a9?x=1") as Link.Invite).lookUp()
  }

  private fun response(call: Call, res: GetInvitationResponse): ByteString {
    val bytes = Call(id = 1, parent_id = call.id, argument = res.encodeByteString()).encodeByteString()
    return Buffer().also { writeVarint(it, bytes.size) }.write(bytes).readByteString()
  }

  @Test
  fun `the link's code is asked for once, at its server`() {
    val network = Certificate(CertificateBody(subject = "Retro Games").encodeByteString())
    val peer = Certificate(CertificateBody(subject = "jbpratt").encodeByteString(), parent = network)
    val invitation = Invitation(data_ = InvitationV0(certificate = Certificate(parent = peer)).encodeByteString())
    answer = { call ->
      assertEquals("bhPfc3a9", GetInvitationRequest.ADAPTER.decode(call.argument).code)
      200 to response(call, GetInvitationResponse(invitation))
    }
    val invite = lookUp()
    assertEquals("Retro Games" to "jbpratt", invite.networkName to invite.inviter)
    assertEquals(listOf("POST /api/invite"), asked)
  }

  @Test
  fun `a server without the invitation fails at once, and can't send the app to another`() {
    val answers =
      listOf<(Call) -> Pair<Int, ByteString>>(
        { 404 to ByteString.EMPTY },
        { 307 to ByteString.EMPTY },
        { 200 to ByteString.EMPTY },
        { 200 to ByteArray(9) { -1 }.toByteString() },
        { 200 to response(it, GetInvitationResponse()) },
      )
    for (a in answers) {
      answer = a
      assertThrows(IOException::class.java) { lookUp() }
    }
    assertEquals(List(answers.size) { "POST /api/invite" }, asked)
  }
}
