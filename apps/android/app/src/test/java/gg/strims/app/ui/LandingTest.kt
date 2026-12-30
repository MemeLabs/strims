// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.auth.v1.PairingToken
import gg.strims.auth.v1.ServerUserThing
import gg.strims.profile.v1.Profile
import java.io.IOException
import kotlin.random.Random
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class LandingTest {
  @get:Rule val compose = createComposeRule()

  private val token =
    PairingToken(
      auth = ServerUserThing(id = 1, unencrypted = ServerUserThing.Unencrypted(1, Random(1).nextBytes(400).toByteString())),
      profile = Profile(name = "test_user"),
    )
  private val text = token.encodeByteString().base64()

  @Test
  fun `a server's address may be a host or a page's`() {
    assertEquals("wss://next.strims.gg", serverAddress(" next.strims.gg "))
    assertEquals("wss://next.strims.gg:8443/api", serverAddress("next.strims.gg:8443/api"))
    assertEquals("wss://next.strims.gg/api", serverAddress("HTTPS://next.strims.gg/api"))
    assertEquals("ws://192.168.1.20:8082/api", serverAddress("http://192.168.1.20:8082/api"))
    assertEquals("wss://localhost", serverAddress("localhost"))
    assertEquals("ws://[::1]:80/api", serverAddress("ws://[::1]:80/api"))
    for (bad in listOf("", "hello", "ftp://next.strims.gg", "wss://", "two words.com", "a.b:port")) {
      assertNull(bad, serverAddress(bad))
    }
  }

  @Test
  fun `an insecure address is refused by a build that can't use it`() {
    fun error(address: String, vararg allowed: String) = addressError(address) { it in allowed }
    assertEquals(Phrase(R.string.landing_urlInsecure), error("ws://192.168.1.20:8082/api"))
    assertNull(error("ws://192.168.1.20:8082/api", "192.168.1.20"))
    assertNull(error("wss://192.168.1.20:8082/api"))
    assertNull(error(""))
    assertEquals(Phrase(R.string.landing_urlInvalid), error("hello"))
  }

  @Test
  fun `a timeout reads as one`() {
    val timeout =
      assertThrows(TimeoutCancellationException::class.java) {
        runBlocking { withTimeout(1.milliseconds) { awaitCancellation() } }
      }
    assertEquals(Phrase(R.string.common_noAnswer), timeout.phrase(R.string.common_connectionFailed))
    assertEquals(Phrase.Quote("refused"), IOException("refused").phrase(R.string.common_connectionFailed))
  }

  @Test
  fun `a pairing token is read wrapped, and nothing else is one`() {
    assertEquals(token, parsePairingToken(text.chunked(64).joinToString("\n")))
    for (bad in listOf("", " ", "hello!", text.take(100), "https://strims.gg")) assertNull(bad, parsePairingToken(bad))
  }

  @Test
  fun `a QR code is read from the middle of a camera's picture`() {
    val code = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0)
    val (width, height, stride) = listOf(1920, 1080, 1984)
    val scale = 900 / code.width
    val left = (width - code.width * scale) / 2
    val top = (height - code.height * scale) / 2
    val luma = ByteArray(stride * height) { 100 }
    // On its side, as a phone's sensor sees it.
    for (y in 0 until code.height * scale) for (x in 0 until code.width * scale) {
      luma[(top + y) * stride + left + x] = if (code[y / scale, code.width - 1 - x / scale]) 20 else -56
    }
    assertEquals(text, readQr(luma, stride, width, height, 900))
    assertNull(readQr(ByteArray(stride * height) { 100 }, stride, width, height, 900))
  }

  @Test
  fun `a pasted token is signed in with`() {
    var submitted: ProfileFormValues? = null
    compose.setContent {
      LandingPage {
        val pairing = remember { mutableStateOf<PairingToken?>(null) }
        ProfileForm(
          "Log in",
          "Create profile",
          {},
          { submitted = it },
          initialName = "test_user",
          initialServerAddress = "next.strims.gg",
          pairingToken = pairing.value,
          onPairingToken = { pairing.value = it },
        )
      }
    }
    compose.onNodeWithContentDescription("Password").performTextInput("hunter2")
    compose.onNodeWithText("ADVANCED").performClick()
    compose.onNodeWithText("Paste").performClick()
    compose.onNodeWithText("Done").performClick()
    compose.onNodeWithContentDescription("Pairing token").assertIsDisplayed().performTextInput(text)
    compose.onNodeWithText("Done").performClick()
    compose.onNodeWithContentDescription("Pairing token").assertDoesNotExist()
    compose.onNodeWithText("Log in").performSemanticsAction(SemanticsActions.OnClick)
    compose.runOnIdle {
      assertEquals(ProfileFormValues("test_user", "hunter2", "wss://next.strims.gg", false, token), submitted)
    }
  }
}
