// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.icu.text.MessageFormat
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import gg.strims.app.Phrase

/** Message [id] of assets/locales in the user's language, with the ICU arguments it names. */
@Composable fun tr(@StringRes id: Int, vararg args: Pair<String, Any>): String = format(id, mapOf(*args))

@Composable
fun tr(phrase: Phrase): String =
  when (phrase) {
    is Phrase.Quote -> phrase.text
    is Phrase.Message -> format(phrase.id, phrase.args.mapValues { (_, arg) -> if (arg is Phrase) tr(arg) else arg })
  }

@Composable
private fun format(@StringRes id: Int, args: Map<String, Any>): String {
  val message = stringResource(id)
  if ('{' !in message && "''" !in message) return message
  return MessageFormat(message, LocalConfiguration.current.locales[0]).format(args)
}

/** Names what a screen reader can't read, in message [id]. */
@Composable
fun Modifier.describedAs(@StringRes id: Int, vararg args: Pair<String, Any>): Modifier {
  val description = tr(id, *args)
  return semantics { contentDescription = description }
}
