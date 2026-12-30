// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.app.Application
import androidx.activity.compose.setContent
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import com.squareup.wire.Message
import gg.strims.app.StoryActivity
import gg.strims.app.fakeNode
import gg.strims.debug.v1.ListMockStreamsResponse
import gg.strims.debug.v1.StartMockStreamRequest
import gg.strims.debug.v1.StartMockStreamResponse
import gg.strims.network.v1.GetNetworkResponse
import gg.strims.network.v1.ListNetworksResponse
import gg.strims.network.v1.Network
import gg.strims.network.v1.ServerConfig
import gg.strims.network.v1.bootstrap.BootstrapClient
import gg.strims.network.v1.bootstrap.ListBootstrapClientsResponse
import gg.strims.type.Certificate
import gg.strims.type.CertificateBody
import gg.strims.video.v1.HLSEgressIsSupportedResponse
import gg.strims.video.v1.VideoIngressIsSupportedResponse
import okio.ByteString
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class PagesTest {
  @get:Rule val compose = createAndroidComposeRule<StoryActivity>()

  private val calls = mutableMapOf<String, ByteString>()

  private fun show(page: Page, vararg answers: Pair<String, Message<*, *>>) {
    val nav =
      mapOf(
        "VideoIngress.IsSupported" to VideoIngressIsSupportedResponse(),
        "HLSEgress.IsSupported" to HLSEgressIsSupportedResponse(),
      )
    val node = fakeNode(nav + answers) { method, request -> calls[method] = request }
    compose.runOnUiThread {
      compose.activity.setContent {
        SettingsOverlay(true, node, rememberCoroutineScope(), ChatOnLeft(true) {}, {}, page)
      }
    }
  }

  @Test
  fun `a mock stream's decimals are cut`() {
    val certificate = Certificate(CertificateBody(key = "key".encodeUtf8(), subject = "Strims").encodeByteString())
    show(
      Page.MockStreams,
      "Debug.ListMockStreams" to ListMockStreamsResponse(),
      "Debug.StartMockStream" to StartMockStreamResponse(),
      "NetworkFrontend.List" to ListNetworksResponse(listOf(Network(certificate = certificate))),
    )
    compose.onNodeWithContentDescription("Bitrate (kbps)").performTextReplacement("6000.5")
    compose.onNodeWithContentDescription("Network").performScrollTo().performClick()
    compose.onNodeWithText("Strims").performClick()
    compose.onNodeWithText("Start mock stream").performScrollTo().performClick()
    compose.waitForIdle()
    val sent = StartMockStreamRequest.ADAPTER.decode(calls.getValue("Debug.StartMockStream"))
    assertEquals(StartMockStreamRequest(6000, 1000, 60_000, "key".encodeUtf8()), sent)
  }

  @Test
  fun `clients of other kinds are kept from the list, but there are some`() {
    show(
      Page.BootstrapClients,
      "BootstrapFrontend.ListClients" to ListBootstrapClientsResponse(listOf(BootstrapClient(1))),
    )
    compose.onNodeWithText("URL").assertExists()
    compose.onAllNodesWithContentDescription("Actions for ").assertCountEquals(0)
    compose.onNodeWithText("Create Bootstrap").assertDoesNotExist()
  }

  @Test
  fun `turning Twitch on asks for nothing yet`() {
    show(Page.NetworkDirectory(1), "NetworkFrontend.Get" to GetNetworkResponse(Network(1, server_config = ServerConfig())))
    compose.onNodeWithContentDescription("Twitch client ID").performClick()
    compose.onNodeWithContentDescription("Twitch client secret").performClick()
    compose.onNodeWithText("ALLOW TWITCH EMBED").performClick()
    compose.onNodeWithText("Twitch client ID required").assertDoesNotExist()
    compose.onNodeWithText("Update Network").performScrollTo().performClick()
    compose.onNodeWithText("Twitch client ID required").assertExists()
  }
}
