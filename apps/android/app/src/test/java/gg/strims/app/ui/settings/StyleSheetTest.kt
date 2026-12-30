// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.ppspp.proto.StyleSheet
import gg.strims.type.Image
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class StyleSheetTest {
  private val form = Form(CoroutineScope(Dispatchers.Unconfined))
  private val card = StyleSheet.Asset("RedCard", Image(width = 1))
  private val compiled = StyleSheet(".this { &:hover { top: 0; } }", ".this:hover { top: 0; }", listOf(card))

  private fun sent(sheet: StyleSheetFields): StyleSheet? {
    var sent: StyleSheet? = StyleSheet("never sent")
    form.submit { sent = sheet.value }
    return sent
  }

  @Test
  fun `a text left alone keeps the CSS the web compiled of it`() {
    val sheet = StyleSheetFields(form, compiled)
    sheet.add(StyleSheet.Asset("YellowCard", card.image))
    assertEquals(compiled.copy(assets = listOf(card, StyleSheet.Asset("YellowCard", card.image))), sent(sheet))
    sheet.scss.value = ".this {}"
    sheet.scss.value = compiled.scss
    assertEquals(compiled.css, sent(sheet)?.css)
  }

  @Test
  fun `a changed text is sent only if it is its own CSS`() {
    val sheet = StyleSheetFields(form, compiled)
    sheet.scss.value = ".this { &:hover { top: 1px; } }"
    assertEquals("never sent", sent(sheet)?.scss)
    assertEquals(Phrase(R.string.settings_chatStyle_notPlainCss), sheet.scss.error)
    val css = ".this:hover { top: 1px; }"
    sheet.scss.value = css
    assertEquals(StyleSheet(css, css, listOf(card)), sent(sheet))
  }

  @Test
  fun `an asset needs its name and picture until it is removed`() {
    val sheet = StyleSheetFields(form, null)
    sheet.add()
    assertEquals("never sent", sent(sheet)?.scss)
    sheet.remove(sheet.assets.single())
    assertNull(sent(sheet))
  }
}
