// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.Intent
import android.net.Uri
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.rpc.SvcTest
import gg.strims.app.ui.ProfileFormValues
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class MainActivityTest : SvcTest() {
  @get:Rule val compose = createEmptyComposeRule()

  private fun await(condition: () -> Boolean) =
    compose.waitUntil(20_000) {
      compose.waitForIdle()
      condition()
    }

  private fun await(text: String) = await { compose.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }

  @Test
  fun `a link opened before signing in is opened after it, once`() {
    val context = ApplicationProvider.getApplicationContext<android.app.Application>()
    val view = Intent(Intent.ACTION_VIEW, Uri.parse("strims://next.strims.gg/invite/bhPfc3a9"))
    view.addCategory(Intent.CATEGORY_BROWSABLE).setPackage(context.packageName)
    assertEquals(MainActivity::class.java.name, context.packageManager.resolveActivity(view, 0)?.activityInfo?.name)

    ActivityScenario.launch<MainActivity>(view.setClass(context, MainActivity::class.java)).use { scenario ->
      // There is no profile to log in with yet.
      await("Create Profile")
      scenario.recreate()
      lateinit var model: AppModel
      scenario.onActivity { model = ViewModelProvider(it)[AppModel::class.java] }
      model.launch { signUp(ProfileFormValues("tester", "hunter2", "ws://127.0.0.1:$port/api", false)) }
      await("Ask next.strims.gg for this invitation?")
      compose.onNodeWithText("Reject invitation").performClick()
      compose.waitForIdle()
      compose.onNodeWithText("Ask next.strims.gg for this invitation?").assertDoesNotExist()
      assertNull(model.link.value)
      model.openLink("https://strims.example/nothing")
      await("The app can't open this link.")
      model.launch { signOut() }
    }
  }

  @Test
  fun `a login that fails keeps its form, which another form opened doesn't get`() {
    ActivityScenario.launch(MainActivity::class.java).use { scenario ->
      await("Create Profile")
      compose.onNodeWithText("Log in").performSemanticsAction(SemanticsActions.OnClick)
      compose.onNodeWithContentDescription("Profile Name").performTextInput("tester")
      compose.onNodeWithContentDescription("Password").performTextInput("hunter2")
      compose.onNodeWithText("ADVANCED").performSemanticsAction(SemanticsActions.OnClick)
      compose.onNodeWithContentDescription("Server address").performTextInput("ws://127.0.0.1:1/api")
      compose.onNodeWithText("Log in").performSemanticsAction(SemanticsActions.OnClick)
      await { compose.onAllNodesWithText("tester").fetchSemanticsNodes().isNotEmpty() }
      scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
      compose.waitForIdle()
      compose.onNodeWithText("tester").assertDoesNotExist()

      // Signed up from the form, then signed in with the profile kept.
      compose.onNodeWithContentDescription("Profile Name").performTextInput("tester")
      compose.onNodeWithContentDescription("Password").performTextInput("hunter2")
      compose.onNodeWithText("ADVANCED").performSemanticsAction(SemanticsActions.OnClick)
      compose.onNodeWithContentDescription("Server address").performTextInput("ws://127.0.0.1:$port/api")
      compose.onNodeWithText("Create Profile").performSemanticsAction(SemanticsActions.OnClick)
      lateinit var model: AppModel
      scenario.onActivity { model = ViewModelProvider(it)[AppModel::class.java] }
      repeat(2) {
        await { model.session.state.value.frontend != null }
        model.launch { signOut() }
        await("tester")
        compose.onNodeWithText("tester").performSemanticsAction(SemanticsActions.OnClick)
      }
      await { model.session.state.value.frontend != null }
      model.launch { signOut() }
      await("tester")
    }
  }

  @Test
  fun `a link to a network is opened over the settings`() {
    ActivityScenario.launch(MainActivity::class.java).use { scenario ->
      lateinit var model: AppModel
      scenario.onActivity { model = ViewModelProvider(it)[AppModel::class.java] }
      model.launch { signUp(ProfileFormValues("tester", "hunter2", "ws://127.0.0.1:$port/api", false)) }
      await { model.session.state.value.frontend != null }
      val id = runBlocking { model.networks.create("net", null) }
      await { model.networks.state.value.networks[id] != null }
      val button = SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button)
      compose.onNode(hasContentDescription("Settings") and button).performClick()
      compose.waitForIdle()
      compose.onNodeWithContentDescription("Close settings").assertExists()
      val key = model.networks.state.value.networks.getValue(id).key.base64Url()
      model.openLink("strims:///directory/$key")
      await { model.networks.state.value.selected == id }
      compose.waitForIdle()
      compose.onNodeWithContentDescription("Close settings").assertDoesNotExist()
      // Found to lead nowhere in the background, it's told of once the user is back.
      model.openLink("strims:///directory/AAAA")
      compose.waitForIdle()
      scenario.moveToState(Lifecycle.State.CREATED)
      compose.mainClock.advanceTimeBy(11_000)
      compose.waitForIdle()
      assertEquals("strims:///directory/AAAA", model.link.value)
      scenario.moveToState(Lifecycle.State.RESUMED)
      await("This link is to a network you aren't in.")
      assertNull(model.link.value)
      model.openLink("strims://" + "x".repeat(1_000_000))
      assertTrue(model.link.value.orEmpty().length < 10_000)
      model.launch { signOut() }
    }
  }
}
