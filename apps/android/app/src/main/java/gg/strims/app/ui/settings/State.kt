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
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.positionInRoot
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.ui.Anchor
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

  /** Whether there is nothing yet to show, and no reason why. */
  val loading: Boolean
    get() = value == null && error == null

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

/** An input's value, checked when the input is left or its form sent, and from then on as it changes. */
@Stable
internal open class Field<T>(initial: T, private val check: (T) -> Phrase?) {
  private var saved by mutableStateOf(initial)
  private var current by mutableStateOf(initial)
  private var checked by mutableStateOf<Checked<T>?>(null)
  private var sent = false

  /** Whether it can be edited. If not, nothing is wrong with it, as the reader couldn't put it right. */
  var enabled by mutableStateOf(true)

  /** Where a refused form finds the input. */
  val anchor = Anchor()

  var value: T
    get() = current
    set(value) {
      current = value
      if (sent) judge()
    }

  val problem: Phrase?
    get() = if (enabled) check(value) else null

  /** What was wrong when last checked, unless another field has put it right. */
  val error: Phrase?
    get() = checked?.let { (value, wrong) -> wrong?.takeIf { enabled && check(value) != null } }

  val dirty: Boolean
    get() = value != saved

  private fun judge() {
    checked = Checked(value, problem)
  }

  /** The input lost the focus. */
  open fun leave() {
    if (!sent) judge()
  }

  /** Forgets the error. */
  fun clearError() {
    checked = null
  }

  /** The form was sent. */
  open fun send() {
    judge()
    sent = true
  }

  /** What takes the value there is now as the one the node has. */
  fun saving(): () -> Unit {
    val value = value
    return {
      saved = value
      checked = null
      sent = false
    }
  }

  private data class Checked<T>(val value: T, val problem: Phrase?)
}

/** Words, and one being [typed], which is dropped unless it's added. */
@Stable
internal class Tags(initial: List<String>) : Field<List<String>>(initial, { null }) {
  var typed by mutableStateOf("")

  override fun leave() {
    typed = ""
    super.leave()
  }

  override fun send() {
    typed = ""
    super.send()
  }
}

@Stable
internal class Form(scope: CoroutineScope) : Task(scope) {
  private val fields = mutableStateListOf<Field<*>>()
  private val texts = mutableMapOf<Field<*>, LayoutCoordinates>()
  private val buttons = mutableMapOf<Any, Pair<LayoutCoordinates, () -> Unit>>()

  /** The lowest text field, whose keyboard sends the form. */
  var lastText by mutableStateOf<Field<*>?>(null)
    private set

  val dirty: Boolean
    get() = fields.any { it.dirty }

  fun <T> field(initial: T, check: (T) -> Phrase? = { null }): Field<T> = Field(initial, check).also(fields::add)

  fun tags(initial: List<String> = emptyList()): Tags = Tags(initial).also(fields::add)

  fun remove(field: Field<*>) {
    fields.remove(field)
  }

  /** Runs [f] if every field is right, and not twice at once. Else the highest that's wrong is shown. */
  fun submit(f: suspend () -> Unit) {
    if (busy) return
    fields.forEach { it.send() }
    val wrong = fields.filter { it.problem != null }
    if (wrong.isEmpty()) run(f = f)
    else wrong.map { it.anchor }.filter { it.top != null }.minByOrNull { it.top ?: 0f }?.call()
  }

  /** Runs [f] if every field is right, then takes the fields as saved, but for edits made meanwhile. */
  fun save(f: suspend () -> Unit) = submit {
    val sent = fields.map { it.saving() }
    f()
    sent.forEach { it() }
  }

  /** Learns that [field]'s text is at [place], or with null gone. */
  fun placeText(field: Field<*>, place: LayoutCoordinates?) {
    if (place == null) texts -= field else texts[field] = place
    lastText = texts.shown().maxByOrNull { (_, place) -> place.positionInRoot().y }?.key
  }

  /** Learns that a button is at [place], or with null gone. */
  fun placeButton(button: Any, place: LayoutCoordinates?, onPress: () -> Unit = {}) {
    if (place == null) buttons -= button else buttons[button] = place to onPress
  }

  /** Goes on from [field]'s text to the next. */
  fun next(field: Field<*>) {
    val y = texts[field]?.takeIf { it.isAttached }?.positionInRoot()?.y ?: return
    val below = texts.shown().filter { (_, place) -> place.positionInRoot().y > y }
    below.minByOrNull { (_, place) -> place.positionInRoot().y }?.key?.anchor?.focus?.requestFocus()
  }

  /** Presses the form's last button, the one that sends it. */
  fun press() {
    val shown = buttons.values.filter { (place) -> place.isAttached }
    val last = compareBy<Pair<LayoutCoordinates, () -> Unit>>({ it.first.positionInRoot().y }, { it.first.positionInRoot().x })
    shown.maxWithOrNull(last)?.second?.invoke()
  }

  private fun Map<Field<*>, LayoutCoordinates>.shown() = entries.filter { it.value.isAttached }
}

/** The form that a row or button is part of. */
internal val LocalForm = staticCompositionLocalOf<Form?> { null }

internal fun required(@StringRes message: Int): (String) -> Phrase? = { if (it.isBlank()) Phrase(message) else null }
