// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import com.squareup.wire.Message
import gg.strims.app.Phrase
import gg.strims.app.PhraseException
import gg.strims.app.R
import gg.strims.app.settings.cssProblem
import gg.strims.app.settings.cssUrls
import gg.strims.app.settings.missingAsset
import gg.strims.app.ui.RECORD_BYTES
import gg.strims.app.ui.readPicture
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.StyleSheet

private const val MAX_ASSETS = 4

/**
 * The fields of a style sheet. Chat reads its compiled CSS, not its SCSS, so without a Sass compiler a text is either
 * the [saved] one, whose CSS is kept, or plain CSS, which is its own.
 */
@Stable
internal class StyleSheetFields(private val form: Form, private val saved: StyleSheet?) {
  private val savedText = saved?.scss.orEmpty()

  val scss =
    form.field(savedText) {
      val names = assets.map { asset -> asset.name.value }
      if (it == savedText) lostAsset(names) else cssProblem(it, names)
    }

  val assets = mutableStateListOf<Asset>()

  /** Null when there's nothing to it. */
  val value: StyleSheet?
    get() =
      StyleSheet(
          scss.value,
          if (scss.value == savedText) saved?.css.orEmpty() else scss.value,
          assets.map { StyleSheet.Asset(it.name.value, it.image.value) },
        )
        .takeIf { it != StyleSheet() }

  /** Chat drops a sheet over a picture that's gone. One the node had already saved without is left be. */
  private fun lostAsset(names: List<String>): Phrase? {
    val lost = saved?.assets.orEmpty().map { it.name } - names.toSet()
    if (lost.isEmpty()) return null
    return cssUrls(saved?.css.orEmpty()).firstOrNull { it in lost }?.let(::missingAsset)
  }

  init {
    saved?.assets?.forEach(::add)
  }

  fun add(asset: StyleSheet.Asset = StyleSheet.Asset()) {
    assets += Asset(asset)
  }

  fun remove(asset: Asset) {
    assets.remove(asset)
    form.remove(asset.name)
    form.remove(asset.image)
  }

  /** A picture the CSS has by [name]. */
  inner class Asset(saved: StyleSheet.Asset) {
    val name = form.field(saved.name, required(R.string.settings_chatStyle_assetNameRequired))
    val image = form.field(saved.image, picture())
  }
}

/** This emote or modifier, if the node takes one so large. Far larger, it would end the connection to the node. */
internal fun <M : Message<M, *>> M.fitting(): M {
  if (adapter.encodedSize(this) > RECORD_BYTES) throw PhraseException(Phrase(R.string.settings_chatStyle_tooLarge))
  return this
}

@Composable
internal fun StyleSheetRows(sheet: StyleSheetFields) {
  TextRow(
    tr(R.string.settings_chatStyle_scss),
    sheet.scss,
    description = tr(R.string.settings_chatStyle_plainCss),
    minLines = 16,
  )
  for (asset in sheet.assets) {
    key(asset) {
      TextRow(
        tr(R.string.settings_form_name),
        asset.name,
        tr(R.string.settings_chatStyle_assetNamePlaceholder),
        required = true,
      )
      ImageRow(tr(R.string.settings_form_image), asset.image, ::readPicture)
      Buttons { Button(tr(R.string.settings_chatStyle_removeAsset)) { sheet.remove(asset) } }
    }
  }
  Buttons { Button(tr(R.string.settings_chatStyle_addAsset), sheet.assets.size < MAX_ASSETS) { sheet.add() } }
}
