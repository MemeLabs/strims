// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.node.LocalNode
import gg.strims.app.rpc.SvcTest
import gg.strims.app.ui.ProfileFormValues
import gg.strims.app.ui.parsePairingToken
import gg.strims.network.v1.CreateServerRequest
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SessionTest : SvcTest() {
  @get:Rule val files = TemporaryFolder()

  private fun session() = Session(files.root, LocalNode(files.root.resolve("node.redb")))

  @Test
  fun aSignInKeptWithARemoteNodeIsGoodInTheAppsNextRun() = runBlocking {
    val first = session()
    first.signUp(ProfileFormValues("tester", "hunter2", "ws://127.0.0.1:$port/api", true))
    assertNull(first.state.value.error)
    first.signOut()

    repeat(2) {
      val next = session()
      assertTrue(next.signIn(next.state.value.linkedProfiles.single()))
      assertNull(next.state.value.error)
      assertEquals("tester", next.state.value.profile?.name)
      next.signOut()
    }

    val last = session()
    val moved = last.state.value.linkedProfiles.single().copy(server_address = "ws://127.0.0.1:1/api")
    assertFalse(last.signIn(moved))
    assertNotNull(last.state.value.error)
  }

  @Test
  fun aPairingTokenSignsInOnAnotherNode() = runBlocking {
    val first = session()
    first.signUp(ProfileFormValues("tester", "hunter2", "ws://127.0.0.1:$port/api", false))
    val frontend = first.state.value.frontend!!
    frontend.networks.createServer(CreateServerRequest(name = "net"))
    val shown = frontend.replication.createPairingToken().token!!.encodeByteString().base64()
    val token = parsePairingToken(shown)

    val second = Session(files.newFolder(), LocalNode(files.root.resolve("other.redb")))
    val address = "ws://127.0.0.1:${startNode()}/api"
    second.signIn(ProfileFormValues("tester", "hunter2", address, false))
    assertNotNull(second.state.value.error)
    second.signIn(ProfileFormValues("tester", "wrong", address, false, token))
    assertNull(second.state.value.profile)
    second.signIn(ProfileFormValues("tester", "hunter2", address, false, token))
    assertNull(second.state.value.error)
    assertEquals(first.state.value.profile?.id, second.state.value.profile?.id)
    first.signOut()
    second.signOut()
  }
}
