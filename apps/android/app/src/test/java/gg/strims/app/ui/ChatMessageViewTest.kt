// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.text.LinkAnnotation
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatMessage
import gg.strims.app.ui.chat.ChatMessageView
import gg.strims.app.ui.chat.MessageActions
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.Message.Entities.Bounds
import okio.ByteString.Companion.encodeUtf8
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class ChatMessageViewTest {
  @get:Rule val compose = createComposeRule()

  private fun show(message: Message) =
    compose.setContent {
      ChatMessageView(
        ChatMessage(1, message),
        continued = false,
        latest = true,
        ChatConfig(),
        null,
        dimmed = false,
        MessageActions({}, {}, {}),
      )
    }

  @Test
  fun onlyWebAddressesAreLinks() {
    val body = "file:///x\n\n\nhttp://a.b"
    val links = listOf(Entities.Link(Bounds(0, 9), "file:///x"), Entities.Link(Bounds(12, 22), "http://a.b"))
    show(Message(body = body, nick = "a", peer_key = "a".encodeUtf8(), entities = Entities(links = links)))
    val text =
      compose
        .onNodeWithText("file:///x   http://a.b", substring = true)
        .fetchSemanticsNode()
        .config[SemanticsProperties.Text]
        .single()
    val urls = text.getLinkAnnotations(0, text.length).mapNotNull { (it.item as? LinkAnnotation.Url)?.url }
    assertEquals(listOf("http://a.b"), urls)
  }
}
