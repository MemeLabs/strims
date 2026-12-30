// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.Intent
import android.net.Uri
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.rpc.SvcTest
import gg.strims.app.ui.ProfileFormValues
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
class MainActivityTest : SvcTest() {
  @get:Rule val compose = createEmptyComposeRule()

  private fun await(text: String) =
    compose.waitUntil(20_000) { compose.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }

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
}
