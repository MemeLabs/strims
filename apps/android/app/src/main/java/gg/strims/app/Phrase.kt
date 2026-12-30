// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.annotation.StringRes
import java.io.IOException
import kotlinx.coroutines.TimeoutCancellationException

/** Text to show, made where the user's language isn't at hand; tr() reads it. */
sealed interface Phrase {
  /** Message [id] of assets/locales. An argument may be a phrase. */
  data class Message(@param:StringRes val id: Int, val args: Map<String, Any>) : Phrase

  /** Someone else's words, such as a node's. */
  data class Quote(val text: String) : Phrase
}

fun Phrase(@StringRes id: Int, vararg args: Pair<String, Any>): Phrase = Phrase.Message(id, mapOf(*args))

/** A failure the app has its own words for. */
class PhraseException(val phrase: Phrase) : IOException(phrase.toString())

/** What went wrong, in the failure's own words if it has any, else in message [otherwise]. */
fun Throwable.phrase(@StringRes otherwise: Int): Phrase =
  when (this) {
    is PhraseException -> phrase
    // Its message is the coroutine library's own.
    is TimeoutCancellationException -> Phrase(R.string.common_noAnswer)
    else -> message?.takeIf(String::isNotBlank)?.let(Phrase::Quote) ?: Phrase(otherwise)
  }
