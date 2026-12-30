// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import gg.strims.app.Phrase
import gg.strims.app.PhraseException
import gg.strims.app.R
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.StyleSheet
import gg.strims.type.Image
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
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
    assertEquals(R.string.settings_chatStyle_badDeclaration, (sheet.scss.error as? Phrase.Message)?.id)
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

  @Test
  fun `a picture is used by the name its asset has now`() {
    val sheet = StyleSheetFields(form, null)
    sheet.scss.value = ".this { background: url(RedCard); }"
    assertEquals("never sent", sent(sheet)?.scss)
    sheet.add(card)
    assertNull(sheet.scss.error)
    sheet.assets.single().name.value = "Card"
    assertEquals(Phrase(R.string.settings_chatStyle_badUrl, "part" to "RedCard"), sheet.scss.error)
  }

  @Test
  fun `a saved text keeps the pictures it uses`() {
    val css = ".this { background: url(RedCard); }"
    val sheet = StyleSheetFields(form, StyleSheet(css, css, listOf(card, card.copy(name = "Spare"))))
    sheet.remove(sheet.assets.last())
    assertEquals(listOf(card), sent(sheet)?.assets)
    sheet.remove(sheet.assets.single())
    assertEquals("never sent", sent(sheet)?.scss)
    assertEquals(Phrase(R.string.settings_chatStyle_badUrl, "part" to "RedCard"), sheet.scss.error)
  }

  @Test
  fun `a decimal may have a comma, which mustn't be read out of a thousand`() {
    assertEquals(listOf(0.001, 6000.5, 1.5, 6.0), listOf("0,001", "6000,5", " 1.5", "6.000").map(::decimal))
    assertEquals(listOf(null, null, null), listOf("6,000", "6,000.5", "NaN").map(::decimal))
  }

  @Test
  fun `an emote the node wouldn't take isn't sent`() {
    val picture = EmoteImage(ByteArray(3 * 1024 * 1024).toByteString())
    assertEquals(1, Emote(images = listOf(picture)).fitting().images.size)
    assertThrows(PhraseException::class.java) { Emote(images = listOf(picture, picture)).fitting() }
  }
}
