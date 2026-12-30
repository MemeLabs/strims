// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.launch

/** What a page reads from the node. */
@Stable
internal class Loaded<T : Any>(private val scope: CoroutineScope, private val load: suspend () -> T) {
  var value by mutableStateOf<T?>(null)
    private set

  var error by mutableStateOf<Phrase?>(null)
    private set

  suspend fun refresh() {
    error = failure {
      value = load()
    }
  }

  fun reload() {
    scope.launch { refresh() }
  }
}

@Composable
internal fun <T : Any> loaded(load: suspend () -> T): Loaded<T> {
  val scope = rememberCoroutineScope()
  val loaded = remember { Loaded(scope, load) }
  LaunchedEffect(loaded) { loaded.refresh() }
  return loaded
}

/** Why [f] failed, or null once it's done. */
private suspend fun failure(f: suspend () -> Unit): Phrase? =
  try {
    f()
    null
  } catch (_: TimeoutCancellationException) {
    Phrase(R.string.common_noAnswer)
  } catch (e: IOException) {
    e.phrase(R.string.common_refused)
  }

/** Changes to the node, and why the last failed. */
@Stable
internal open class Task(private val scope: CoroutineScope) {
  private var running by mutableIntStateOf(0)

  val busy: Boolean
    get() = running > 0

  var error by mutableStateOf<Phrase?>(null)
    private set

  /** Runs [f]; a failure shows after [what], such as settings.autoseed.deleteError. */
  fun run(what: Phrase? = null, f: suspend () -> Unit) {
    running++
    error = null
    scope.launch {
      try {
        error =
          failure(f)?.let { if (what == null) it else Phrase(R.string.common_errorDetail, "what" to what, "why" to it) }
      } finally {
        running--
      }
    }
  }
}

/** An input's value, checked once the input is left or its form sent. */
@Stable
internal open class Field<T>(initial: T, private val check: (T) -> Phrase?) {
  private var saved by mutableStateOf(initial)
  private var left by mutableStateOf(false)
  var value by mutableStateOf(initial)

  val problem: Phrase?
    get() = check(value)

  val error: Phrase?
    get() = if (left) problem else null

  open val dirty: Boolean
    get() = value != saved

  open fun leave() {
    left = true
  }

  /** What takes the value there is now as the one the node has. */
  fun saving(): () -> Unit {
    val sent = value
    return {
      saved = sent
      left = false
    }
  }
}

/** Words, and one being [typed], which counts once it's left. */
@Stable
internal class Tags(initial: List<String>) : Field<List<String>>(initial, { null }) {
  var typed by mutableStateOf("")

  override val dirty: Boolean
    get() = super.dirty || typed.isNotBlank()

  override fun leave() {
    add()
    super.leave()
  }

  fun add(tag: String = typed) {
    if (tag.isNotBlank() && tag.trim() !in value) value += tag.trim()
    typed = ""
  }
}

@Stable
internal class Form(scope: CoroutineScope) : Task(scope) {
  private val fields = mutableStateListOf<Field<*>>()

  val dirty: Boolean
    get() = fields.any { it.dirty }

  fun <T> field(initial: T, check: (T) -> Phrase? = { null }): Field<T> = Field(initial, check).also(fields::add)

  fun tags(initial: List<String> = emptyList()): Tags = Tags(initial).also(fields::add)

  fun remove(field: Field<*>) {
    fields.remove(field)
  }

  /** Runs [f] if every field is right, and not twice at once. */
  fun submit(f: suspend () -> Unit) {
    if (busy) return
    fields.forEach { it.leave() }
    if (fields.all { it.problem == null }) run(f = f)
  }

  /** Runs [f] if every field is right, then takes the fields as saved, but for edits made meanwhile. */
  fun save(f: suspend () -> Unit) = submit {
    val sent = fields.map { it.saving() }
    f()
    sent.forEach { it() }
  }
}

internal fun required(@StringRes message: Int): (String) -> Phrase? = { if (it.isBlank()) Phrase(message) else null }
