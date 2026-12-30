// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import androidx.activity.ComponentActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.window.Dialog
import gg.strims.app.Phrase
import gg.strims.notification.v1.Event
import gg.strims.notification.v1.Notification
import java.io.IOException
import kotlin.time.Duration.Companion.hours
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class ToastsTest {
  @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

  private val scope = CoroutineScope(Dispatchers.Default)

  @After fun cancel() = scope.cancel()

  private fun notification(id: Long, createdAt: Long) =
    Event(notification = Notification(id = id, created_at = createdAt, title = "n$id"))

  private fun Toasts.titles() = shown.value.map { (it.title as? Phrase.Quote)?.text }

  @Test
  fun `a toast fades after a while, then goes`() = runBlocking {
    val toasts = Toasts(scope, 100.milliseconds, 100.milliseconds)
    toasts.show(Phrase.Quote("a"))
    assertFalse(toasts.shown.value.single().closing)
    withTimeout(10.seconds) {
      toasts.shown.first { it.single().closing }
      toasts.shown.first { it.isEmpty() }
    }
    Unit
  }

  @Test
  fun `only the node's new notifications show, until it dismisses them`() {
    val toasts = Toasts(scope, 1.hours)
    val now = 10_000_000L
    val hour = 3_600_000L
    // One a node whose clock is ahead has just made.
    for ((id, at) in listOf(1L to now - hour, 2L to now - 1_000, 3L to now + hour)) toasts.onEvent(notification(id, at), now)
    toasts.show(Phrase.Quote("own"))
    assertEquals(listOf("n2", "n3", "own"), toasts.titles())
    // It's the node's to dismiss.
    toasts.dismiss(toasts.shown.value[0])
    assertEquals(listOf("n2", "n3", "own"), toasts.titles())
    toasts.onEvent(Event(Dismiss = 2), now)
    toasts.dismiss(toasts.shown.value.last())
    assertEquals(listOf("n3"), toasts.titles())
  }

  @Test
  fun `a toast is read out once, and no more of it than is shown`() {
    val toasts = Toasts(scope, 1.hours)
    val accessibility = shadowOf(compose.activity.getSystemService(AccessibilityManager::class.java))
    accessibility.setEnabled(true)
    val dialog = mutableStateOf(false)
    compose.setContent { ToastHost(toasts) { if (dialog.value) Dialog({}) { Box(Modifier.fillMaxSize()) } } }
    toasts.show(Phrase.Quote("Stream failed"), Phrase.Quote("x".repeat(1_000_000)))
    compose.waitForIdle()
    // Its window is made again.
    dialog.value = true
    compose.waitForIdle()
    val read = accessibility.sentAccessibilityEvents.filter { it.eventType == AccessibilityEvent.TYPE_ANNOUNCEMENT }
    assertEquals(listOf("Stream failed\n" + "x".repeat(500)), read.map { it.text.single().toString() })
    compose.onNodeWithText("x".repeat(500)).assertExists()
  }

  @Test
  fun `a toast over a dialog is dismissed by a tap, which the dialog doesn't get`() {
    val toasts = Toasts(scope, 1.hours)
    var taps = 0
    compose.setContent {
      ToastHost(toasts) { Dialog({}) { Box(Modifier.fillMaxSize().clickable { taps++ }) } }
    }
    toasts.error(Phrase.Quote("Stream failed"), IOException("no peers answered"))
    compose.onNodeWithText("no peers answered").assertExists()
    compose.onNodeWithText("Stream failed", useUnmergedTree = true).performClick()
    compose.waitForIdle()
    assertEquals(emptyList<Toast>(), toasts.shown.value)
    assertEquals(0, taps)
    compose.onNodeWithText("Stream failed").assertDoesNotExist()
  }
}
