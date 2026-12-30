// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.saveable.SaverScope
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import okio.ByteString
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
    val name = form.field("", required(R.string.common_nameRequired))
    var sent = 0
    assertNull(name.error)
    form.submit { sent++ }
    assertEquals(Phrase(R.string.common_nameRequired), name.error)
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
    assertEquals(Phrase.Quote("name taken"), form.error)
    assertTrue(form.dirty)
    assertFalse(form.busy)
    form.save {}
    assertNull(form.error)
  }

  @Test
  fun anEditMadeWhileSavingIsNotTakenAsSaved() {
    val form = Form(scope)
    val name = form.field("a")
    val answer = CompletableDeferred<Unit>()
    var sent = 0
    name.value = "b"
    repeat(2) {
      form.save {
        sent++
        answer.await()
      }
    }
    assertEquals(1, sent)
    name.value = "c"
    answer.complete(Unit)
    assertTrue(form.dirty)
    name.value = "b"
    assertFalse(form.dirty)
  }

  @Test
  fun anErrorWaitsForTheFieldToBeLeftUntilTheFormIsSent() {
    val form = Form(scope)
    val name = form.field("", required(R.string.common_nameRequired))
    val wrong = Phrase(R.string.common_nameRequired)
    name.leave()
    assertEquals(wrong, name.error)
    name.value = "a"
    assertEquals(wrong, name.error)
    name.leave()
    assertNull(name.error)
    name.value = ""
    assertNull(name.error)
    form.submit {}
    assertEquals(wrong, name.error)
    name.value = "a"
    assertNull(name.error)
    name.value = ""
    assertEquals(wrong, name.error)
  }

  @Test
  fun aForgottenErrorLeavesTheFieldChanged() {
    val form = Form(scope)
    val name = form.field("a", required(R.string.common_nameRequired))
    name.value = ""
    form.submit {}
    name.clearError()
    assertNull(name.error)
    assertTrue(form.dirty)
    name.value = " "
    assertEquals(Phrase(R.string.common_nameRequired), name.error)
  }

  @Test
  fun anotherFieldTakesAnErrorAwayButBringsNone() {
    val form = Form(scope)
    val twitch = form.field(false)
    val id = form.field("") { if (twitch.value && it.isBlank()) Phrase(R.string.settings_form_valueRequired) else null }
    id.leave()
    twitch.value = true
    assertNull(id.error)
    form.submit {}
    assertEquals(Phrase(R.string.settings_form_valueRequired), id.error)
    twitch.value = false
    assertNull(id.error)
  }

  @Test
  fun aTagStillTypedIsDropped() {
    val form = Form(scope)
    val tags = form.tags(listOf("a"))
    tags.typed = "b"
    assertFalse(form.dirty)
    var sent = emptyList<String>()
    form.submit { sent = tags.value }
    assertEquals(listOf("a"), sent)
    assertEquals("", tags.typed)
  }

  @Test
  fun aNumberTakesAUint32() {
    val field = Form(scope).field("3000000000", wholeNumber(0L..UInt.MAX_VALUE.toLong()))
    assertNull(field.problem)
    assertEquals(3_000_000_000u, field.number.toUInt())
  }

  @Test
  fun changesToRowsRunTogether() {
    val task = Task(scope)
    val answer = CompletableDeferred<Unit>()
    var runs = 0
    val what = Phrase(R.string.settings_autoseed_deleteError)
    repeat(2) {
      task.run(what) {
        runs++
        answer.await()
        throw IOException("")
      }
    }
    assertEquals(2, runs)
    assertTrue(task.busy)
    answer.complete(Unit)
    assertEquals(
      Phrase(R.string.common_errorDetail, "what" to what, "why" to Phrase(R.string.common_refused)),
      task.error,
    )
  }

  private fun settings(page: Page?): Settings {
    val closed =
      object : Transport {
        override fun send(bytes: ByteString) {}

        override fun close() {}
      }
    return Settings(Frontend(RpcClient { closed }), scope, page)
  }

  @Test
  fun aSaveMovesOnOnlyFromTheVisitItWasMadeIn() {
    val settings = settings(Page.NewNetwork)
    val visit = settings.visits
    settings.open(Page.Networks)
    settings.open(Page.NewNetwork)
    settings.leave(visit, Page.EditNetwork(1))
    assertEquals(Page.NewNetwork, settings.page)
    settings.leave(settings.visits, Page.EditNetwork(2))
    assertEquals(Page.EditNetwork(2), settings.page)
  }

  @Test
  fun backReturnsToThePageBefore() {
    val settings = settings(null)
    settings.pick(Section.Networks)
    settings.open(Page.EditNetwork(1))
    settings.navOpen = true
    settings.pick(Section.Debug)
    for (page in listOf(Page.EditNetwork(1), Page.Networks)) {
      assertTrue(settings.goBack())
      assertEquals(page, settings.page)
      assertFalse(settings.navOpen)
    }
    assertTrue(settings.goBack())
    assertTrue(settings.navOpen)
    assertFalse(settings.goBack())
  }

  @Test
  fun aPlaceIsKeptWithThePagesBeforeIt() {
    val settings = settings(null)
    settings.pick(Section.ChatServers)
    settings.open(Page.EditChatServer(1))
    settings.open(Page.NewEmote(1, empty = true))
    val saver = Settings.Saver(settings.frontend, scope)
    val saved = with(saver) { SaverScope { true }.save(settings) }
    val restored = saver.restore(saved)!!
    assertEquals(Section.ChatServers, restored.page.section)
    for (page in listOf(Page.NewEmote(1, empty = true), Page.EditChatServer(1), Page.ChatServers)) {
      assertEquals(page, restored.page)
      assertFalse(restored.navOpen)
      assertTrue(restored.goBack())
    }
    assertTrue(restored.navOpen)
    assertFalse(restored.goBack())
    assertNull(saver.restore(saved.copyOf(saved.size / 2)))
  }

  @Test
  fun backClosesTheMenuOpenedOverAPage() {
    val settings = settings(null)
    settings.pick(Section.Networks)
    settings.navOpen = true
    assertTrue(settings.goBack())
    assertFalse(settings.navOpen)
    assertEquals(Page.Networks, settings.page)
  }

  @Test
  fun backSkipsAFormThatIsDone() {
    val settings = settings(null)
    settings.pick(Section.Networks)
    settings.open(Page.NewNetwork)
    settings.leave(settings.visits, Page.EditNetwork(1))
    settings.open(Page.NetworkIcon(1))
    settings.leave(settings.visits, Page.EditNetwork(1))
    settings.open(Page.NetworkPeers(1))
    settings.back(settings.page)?.invoke()
    assertEquals(Page.EditNetwork(1), settings.page)
    settings.goBack()
    assertEquals(Page.Networks, settings.page)
  }

  @Test
  fun pagesKnowTheirSection() {
    for (section in Section.entries) assertEquals(section, section.page.section)
    assertEquals(Section.ChatServers, Page.EditEmote(1, 2).section)
    assertEquals(Page.EditChatServer(1), Page.NewTag(1, empty = true).parent)
    assertEquals(Page.Tags(1), Page.NewTag(1, empty = false).parent)
  }
}
