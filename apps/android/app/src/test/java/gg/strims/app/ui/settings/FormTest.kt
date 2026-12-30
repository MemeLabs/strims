// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isSelected
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.unit.dp
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.PrimaryButton
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.TextInput
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [36], qualifiers = "w390dp-h844dp-port-mdpi")
@OptIn(ExperimentalTestApi::class)
class FormTest {
  @get:Rule val compose = createComposeRule()

  private val form = Form(CoroutineScope(Dispatchers.Unconfined))
  private var sent = 0

  /** A form that shows only a few of its rows at once. */
  private fun show(enabled: Boolean = true, rows: @Composable () -> Unit) =
    compose.setContent {
      Column(Modifier.height(260.dp)) {
        PageColumn("Page", null) {
          FormGroup(form) {
            rows()
            Buttons { Button("Send", enabled) { form.submit { sent++ } } }
          }
        }
      }
    }

  private fun text(label: String) = compose.onNode(hasContentDescription(label) and hasSetTextAction())

  /** A click where the node is off the screen, too. */
  private fun SemanticsNodeInteraction.press() = performSemanticsAction(SemanticsActions.OnClick)

  @Test
  fun `a refused form goes to its highest wrong field`() {
    // Made in another order than they show.
    val c = form.field("", required(R.string.common_nameRequired))
    val b = form.field("", required(R.string.common_nameRequired))
    val a = form.field("fine", required(R.string.common_nameRequired))
    show {
      TextRow("A", a)
      TextRow("B", b)
      TextRow("C", c)
      repeat(4) { TextRow("More $it", form.field("")) }
    }
    repeat(2) {
      compose.onNodeWithText("Send").performScrollTo()
      text("B").assertIsNotDisplayed()
      compose.onNodeWithText("Send").performClick()
      compose.waitForIdle()
      text("B").assertIsDisplayed().assertIsFocused()
    }
    b.value = "fine"
    compose.onNodeWithText("Send").performScrollTo().performClick()
    text("C").assertIsFocused()
    assertEquals(0, sent)
    c.value = "fine"
    compose.onNodeWithText("Send").performScrollTo().performClick()
    compose.waitForIdle()
    assertEquals(1, sent)
  }

  @Test
  fun `a refused picture comes into view and the text left behind loses the keyboard`() {
    val image = form.field(null, picture())
    val names = List(5) { form.field("") }
    show {
      ImageRow("Picture", image)
      names.forEachIndexed { i, name -> TextRow("Name $i", name) }
    }
    text("Name 4").performScrollTo().performClick().assertIsFocused()
    compose.onNodeWithText("Send").performScrollTo().performClick()
    compose.waitForIdle()
    compose.onNodeWithText("Image is required").assertIsDisplayed()
    text("Name 4").assertIsNotFocused()
  }

  @Test
  fun `a sign-in without a name or a password goes to the first`() {
    var submitted = 0
    compose.setContent { LandingPage { ProfileForm("Log in", "Create", {}, { submitted++ }) } }
    repeat(2) {
      text("Password").performScrollTo().performClick()
      compose.onNodeWithText("Log in").performScrollTo().performClick()
      compose.waitForIdle()
      text("Profile Name").assertIsFocused().assertIsDisplayed()
    }
    text("Profile Name").performTextInput("test_user")
    compose.onNodeWithText("Log in").performScrollTo().performClick()
    compose.waitForIdle()
    text("Password").assertIsFocused().performTextInput("secret")
    compose.onNodeWithText("Log in").performScrollTo().performClick()
    compose.waitForIdle()
    assertEquals(1, submitted)
  }

  @Test
  fun `the keyboard goes to the next text and sends from the last`() {
    val a = form.field("")
    val b = form.field("")
    val on = form.field(false)
    show {
      Buttons { Button("Other") { sent += 100 } }
      TextRow("A", a)
      ToggleRow("On", on)
      TextRow("B", b)
    }
    text("A").performScrollTo().performClick().performImeAction()
    text("B").assertIsFocused().performImeAction()
    compose.waitForIdle()
    assertEquals(1, sent)
    text("A").performScrollTo().performClick().performKeyInput { pressKey(Key.Enter) }
    compose.waitForIdle()
    assertEquals(2, sent)
  }

  @Test
  fun `the keyboard sends a form that can be cancelled`() {
    var pressed = ""
    compose.setContent {
      FormGroup(form) {
        TextRow("A", form.field(""))
        Buttons {
          Button("Cancel") { pressed = "Cancel" }
          Button("Send") { pressed = "Send" }
        }
      }
    }
    text("A").performClick().performImeAction()
    compose.waitForIdle()
    assertEquals("Send", pressed)
  }

  @Test
  fun `a button that is no form's leaves a wrong field alone`() {
    compose.setContent {
      Column {
        TextInput("Most messages", "x", {}, "", Phrase(R.string.chat_settings_maxMessagesInvalid))
        PrimaryButton("Try again") {}
      }
    }
    compose.onNodeWithText("Try again").performClick()
    compose.waitForIdle()
    text("Most messages").assertIsNotFocused()
  }

  @Test
  fun `the keyboard doesn't press a disabled button`() {
    val a = form.field("")
    show(enabled = false) { TextRow("A", a) }
    text("A").performClick().performImeAction()
    compose.waitForIdle()
    assertEquals(0, sent)
  }

  private val options = listOf(1 to "Café", 2 to "Lobby", 3 to "Late night")

  @Test
  fun `a list narrows as its field is typed in`() {
    val network = form.field(3)
    show { SelectRow("Network", network, options) }
    compose.onNodeWithText("Late night").performClick()
    text("Network").assertIsFocused().performTextInput("cafe")
    compose.onNodeWithText("Lobby").assertDoesNotExist()
    compose.onNodeWithText("Café").performClick()
    assertEquals(1, network.value)
    compose.onNodeWithText("Lobby").assertDoesNotExist()

    compose.onNodeWithText("Café").performClick()
    text("Network").performTextInput("l")
    text("Network").performImeAction()
    assertEquals(2, network.value)

    compose.onNodeWithText("Lobby").performClick()
    text("Network").performTextInput("zzz")
    compose.onNodeWithText("No options").assertExists()
    text("Network").performImeAction()
    assertEquals(2, network.value)
  }

  @Test
  fun `a long list keeps what would be picked in view`() {
    val network = form.field(150)
    val many = mutableStateOf(emptyList<Pair<Int, String>>())
    show { SelectRow("Network", network, many.value, "Select network") }
    compose.onNodeWithText("Select network").performClick()
    many.value = (1..200).map { it to "Item $it" }
    compose.waitForIdle()
    compose.onNode(hasText("Item 150") and isSelected()).assertIsDisplayed()
    text("Network").performTextInput("1")
    compose.waitForIdle()
    compose.onNode(hasText("Item 1") and isSelected()).assertIsDisplayed()
  }

  @Test
  fun `a text tapped while a list is typed in takes the keyboard`() {
    val network = form.field(3)
    show {
      SelectRow("Network", network, options)
      TextRow("Name", form.field(""))
    }
    compose.onNodeWithText("Late night").performClick()
    text("Network").assertIsFocused()
    text("Name").performClick()
    compose.waitForIdle()
    text("Name").assertIsFocused()
    compose.onNodeWithText("Lobby").assertDoesNotExist()
  }

  @Test
  fun `a list without a filter leaves the keyboard down`() {
    val network = form.field(3)
    show { SelectRow("Network", network, options, searchable = false) }
    compose.onNodeWithText("Late night").performClick()
    text("Network").assertDoesNotExist()
    compose.onNodeWithText("Lobby").performClick()
    assertEquals(2, network.value)
  }

  @Test
  fun `a list says it's loading, and left empty that it's required`() {
    val network = form.field(null, networkRequired)
    val loading = mutableStateOf(true)
    show { SelectRow("Network", network, emptyList(), "Select network", loading = loading.value) }
    compose.onNodeWithText("Select network").performClick()
    compose.onNodeWithText("Loading…").assertExists()
    loading.value = false
    compose.onNodeWithText("No options").assertExists()
    compose.onNodeWithText("Network is required").assertDoesNotExist()
    text("Network").performImeAction()
    compose.onNodeWithText("Network is required").assertExists()
  }

  @Test
  fun `tags are picked, made up and removed in the field`() {
    val tags = form.tags(listOf("retro"))
    val name = form.field("")
    show {
      TextRow("Name", name)
      TagsRow("Tags", tags, listOf("retro", "comfy", "music"))
    }
    text("Tags").performClick()
    compose.onNodeWithText("comfy").performClick()
    assertEquals(listOf("retro", "comfy"), tags.value)
    text("Tags").performTextInput("late night ")
    compose.onNodeWithText("Create \"late night\"").performClick()
    assertEquals(listOf("retro", "comfy", "late night"), tags.value)
    // One there already isn't offered again, in capitals or not.
    text("Tags").performTextInput("Retro")
    compose.onNodeWithText("No options").assertExists()
    text("Tags").performTextReplacement("mus")
    text("Tags").performImeAction()
    assertEquals("music", tags.value.last())
    text("Tags").performKeyInput { pressKey(Key.Backspace) }
    compose.onNodeWithContentDescription("Remove retro").performClick()
    assertEquals(listOf("comfy", "late night"), tags.value)
    text("Tags").performTextInput("half")
    text("Name").performScrollTo().performClick()
    compose.waitForIdle()
    assertEquals("", tags.typed)
    compose.onNodeWithContentDescription("Clear").performClick()
    assertEquals(emptyList<String>(), tags.value)
  }

  @Test
  fun `a name too long for the table can be scrolled to, beside a menu that stays`() {
    val long = "a-name-" + "much-".repeat(20) + "too-long"
    var opened = 0
    compose.setContent {
      Column(Modifier.width(390.dp)) {
        TablePage(
          "Table",
          null,
          loaded { listOf(long, "short") },
          Task(CoroutineScope(Dispatchers.Unconfined)),
          listOf(TableColumn(R.string.settings_form_name), TableColumn(R.string.settings_form_labels)),
          id = { it.length.toLong() },
          menu = { listOf(MenuItem(R.string.common_delete) {}) },
          labels = { listOf("label ${it.length}") },
          onOpen = { opened++ },
        ) {
          listOf(it)
        }
      }
    }
    // The row that opens is one node of all its texts.
    val label = compose.onNodeWithText("label 5", useUnmergedTree = true)
    label.assertIsNotDisplayed()
    repeat(8) { compose.onNodeWithText("short").performTouchInput { swipeLeft(startX = 300f, endX = 0f) } }
    compose.waitForIdle()
    label.assertIsDisplayed()
    compose.onNodeWithContentDescription("Actions for $long").assertIsDisplayed()
    assertEquals(0, opened)
    label.performClick()
    assertEquals(1, opened)
  }

  @Test
  fun `a time has its year and seconds`() {
    var time = ""
    compose.setContent { time = formatTime(1_798_603_445) }
    compose.waitForIdle()
    assertTrue(time, Regex("""\d+/\d+/202[67], \d+:\d\d:05\W[AP]M""").matches(time))
  }
}
