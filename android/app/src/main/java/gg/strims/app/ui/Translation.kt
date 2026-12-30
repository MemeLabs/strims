// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.icu.text.MessageFormat
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource

/** Message [id] of assets/locales in the user's language, with the ICU arguments it names. */
@Composable
fun tr(@StringRes id: Int, vararg args: Pair<String, Any>): String {
  val message = stringResource(id)
  if ('{' !in message && "''" !in message) return message
  return MessageFormat(message, LocalConfiguration.current.locales[0]).format(mapOf(*args))
}
