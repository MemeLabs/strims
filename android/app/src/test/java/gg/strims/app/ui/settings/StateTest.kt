// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StateTest {
  private val scope = CoroutineScope(Dispatchers.Unconfined)

  @Test
  fun aFormSendsOnlyWhatIsRight() {
    val form = Form(scope)
    val name = form.field("", required("Name is required"))
    var sent = 0
    assertNull(name.error)
    form.submit { sent++ }
    assertEquals("Name is required", name.error)
    assertEquals(0, sent)
    name.value = "lobby"
    assertNull(name.error)
    assertTrue(form.dirty)
    form.save { sent++ }
    assertEquals(1, sent)
    assertFalse(form.dirty)
  }

  @Test
  fun aFailedSaveKeepsTheEditAndSaysWhy() {
    val form = Form(scope)
    val name = form.field("a")
    name.value = "b"
    form.save { throw IOException("name taken") }
    assertEquals("name taken", form.error)
    assertTrue(form.dirty)
    assertFalse(form.busy)
    form.save {}
    assertNull(form.error)
  }

  @Test
  fun oneChangeAtATime() {
    val task = Task(scope)
    val answer = CompletableDeferred<Unit>()
    var runs = 0
    repeat(2) {
      task.run("Error deleting the rule") {
        runs++
        answer.await()
        throw IOException("")
      }
    }
    assertEquals(1, runs)
    assertTrue(task.busy)
    answer.complete(Unit)
    assertEquals("Error deleting the rule: The server couldn't do this.", task.error)
  }

  @Test
  fun pagesKnowTheirSection() {
    for (section in Section.entries) assertEquals(section, section.page.section)
    assertEquals(Section.ChatServers, Page.EditEmote(1, 2).section)
    assertEquals(Page.EditChatServer(1), Page.NewTag(1, empty = true).parent)
    assertEquals(Page.Tags(1), Page.NewTag(1, empty = false).parent)
  }
}
