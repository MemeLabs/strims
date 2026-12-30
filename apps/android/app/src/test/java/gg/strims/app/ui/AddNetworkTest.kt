// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextReplacement
import gg.strims.app.session.Invite
import gg.strims.app.session.JoinedNetwork
import gg.strims.app.session.Link
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworksState
import gg.strims.app.session.parseLink
import gg.strims.network.v1.Invitation
import gg.strims.network.v1.InvitationV0
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.type.Image
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import okio.ByteString.Companion.encodeUtf8
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class AddNetworkTest {
  @get:Rule val compose = createComposeRule()

  private val scope = CoroutineScope(Dispatchers.Unconfined)
  private val calls = mutableListOf<String>()
  private val answer = CompletableDeferred<Long>()
  private val actions =
    object : NetworkActions {
      override fun select(id: Long?) {
        calls += "select $id"
      }

      override suspend fun create(name: String, icon: Image?): Long {
        calls += "create"
        return answer.await().also { calls += "created" }
      }

      override suspend fun join(invite: Invite, servers: List<BootstrapClient>, alias: String): Long {
        calls += "join $alias"
        return answer.await()
      }
    }

  private val invite: Invite = run {
    val network = Certificate(CertificateBody(key = "key".encodeUtf8(), subject = "Retro Games").encodeByteString())
    val peer = Certificate(CertificateBody(subject = "jbpratt").encodeByteString(), parent = network)
    Invite.of(Invitation(data_ = InvitationV0(certificate = Certificate(parent = peer)).encodeByteString()))!!
  }

  @After fun cancel() = scope.cancel()

  private fun close(toasts: Toasts) {
    val open = mutableStateOf(true)
    compose.setContent {
      ToastHost(toasts) {
        if (open.value) AddNetworkDialog("me", NetworksState(), actions, { open.value = false }, scope = scope)
      }
    }
    compose.onNodeWithText("Create").performClick()
    compose.onNodeWithContentDescription("Close").performClick()
    compose.waitForIdle()
  }

  @Test
  fun `a network is made though its dialog closes, and isn't jumped to`() {
    close(Toasts(scope))
    compose.runOnIdle { answer.complete(1) }
    assertEquals(listOf("create", "created"), calls)
  }

  @Test
  fun `a network that can't be made once its dialog is closed is told of`() {
    val toasts = Toasts(scope)
    close(toasts)
    compose.runOnIdle { answer.completeExceptionally(IOException("no room")) }
    compose.onNodeWithText("no room").assertExists()
  }

  @Test
  fun `an alias is checked once left, then as it's typed`() {
    compose.setContent { AddNetworkDialog("me", NetworksState(), actions, {}, AddNetworkPage.Accept(invite), scope) }
    val error = "Name must be 3 to 20 letters, numbers or underscores"
    val alias = compose.onNodeWithContentDescription("Alias")
    // The profile's own name is too short here.
    compose.onNodeWithText(error).assertExists()
    alias.performClick()
    alias.performTextReplacement("b")
    compose.onNodeWithText("Continue").performClick()
    compose.onNodeWithText(error).assertExists()
    alias.performTextReplacement("bob")
    compose.onNodeWithText(error).assertDoesNotExist()
    alias.performImeAction()
    compose.waitForIdle()
    assertEquals(listOf("join bob"), calls)
  }

  @Test
  fun `a link's server is asked only once the user agrees, and joining is asked again`() {
    val asked = mutableListOf<Link.Invite>()
    val link = parseLink("strims://next.strims.gg/invite/bhPfc3a9") as Link.Invite
    val networks = mutableStateOf(NetworksState())
    compose.setContent {
      InviteLinkDialog(link, "bob", networks.value, actions, scope, { calls += "close" }) {
        asked += it
        invite
      }
    }
    compose.onNodeWithText("Ask next.strims.gg for this invitation?").assertExists()
    assertEquals(emptyList<Link.Invite>(), asked)
    compose.onNodeWithText("Continue").performClick()
    compose.onNodeWithText("Retro Games").assertExists()
    assertEquals(listOf(link), asked)
    assertEquals(emptyList<String>(), calls)
    // One already joined is shown.
    networks.value = NetworksState(mapOf(5L to JoinedNetwork(5, "key".encodeUtf8(), "Retro Games", 0)))
    compose.waitForIdle()
    assertEquals(listOf("select 5", "close"), calls)
  }

  @Test
  fun `a link opened while another's network is being joined isn't closed with it`() {
    val link = mutableStateOf(parseLink("strims://next.strims.gg/invite/bhPfc3a9") as Link.Invite)
    compose.setContent {
      InviteLinkDialog(link.value, "bob", NetworksState(), actions, scope, { calls += "close" }) { invite }
    }
    compose.onNodeWithText("Continue").performClick()
    compose.onNodeWithText("Retro Games").assertExists()
    compose.onNodeWithText("Continue").performClick()
    compose.waitForIdle()
    link.value = parseLink("strims://other.strims.gg/invite/bhPfc3a9") as Link.Invite
    compose.onNodeWithText("Ask other.strims.gg for this invitation?").assertExists()
    compose.runOnIdle { answer.complete(1) }
    compose.waitForIdle()
    assertEquals(listOf("join bob"), calls)
  }
}
