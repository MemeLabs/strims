// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.Phrase
import gg.strims.app.R
import kotlinx.coroutines.launch

internal val inputShape = RoundedCornerShape(4.dp)
internal val inset = Color.Black.copy(alpha = 0.25f)

/** Where an input is, for a refused form to lead to. */
@Stable
class Anchor {
  /** The input's focus, which its field attaches. */
  val focus = FocusRequester()
  internal val view = BringIntoViewRequester()
  internal var place: LayoutCoordinates? = null
  internal var called by mutableStateOf(false)

  /** How far down the window it is, if it's there. */
  val top: Float?
    get() = place?.takeIf { it.isAttached }?.positionInRoot()?.y

  /** Scrolls to the input and focuses it. */
  fun call() {
    called = true
  }
}

/** The input [anchor] leads to, with its label and error. */
@Composable
fun Modifier.anchored(anchor: Anchor): Modifier {
  val focus = LocalFocusManager.current
  LaunchedEffect(anchor.called) {
    if (!anchor.called) return@LaunchedEffect
    try {
      awaitLayout()
      // Under a finger only a text field takes focus, and the keyboard of the one left would stay.
      if (!anchor.focus.requestFocus()) focus.clearFocus()
      anchor.view.bringIntoView()
    } finally {
      anchor.called = false
    }
  }
  return onGloballyPositioned { anchor.place = it }.bringIntoViewRequester(anchor.view)
}

/** Waits until what has changed, such as a new error, is laid out. */
private suspend fun awaitLayout() = repeat(2) { withFrameNanos {} }

/** A window's [TextInput]s with errors, and the buttons that may have caused them. */
private class WindowInputs {
  val wrong = mutableSetOf<Anchor>()
  var buttons = 0

  suspend fun callFirst() {
    awaitLayout()
    if (buttons > 0) wrong.filter { it.top != null }.minByOrNull { it.top ?: 0f }?.call()
  }
}

@Composable
private fun windowInputs(): WindowInputs {
  val view = LocalView.current
  return remember(view) {
    view.getTag(R.id.window_inputs) as? WindowInputs
      ?: WindowInputs().also { view.setTag(R.id.window_inputs, it) }
  }
}

/** [submit], and then the first input it finds wrong, if any. */
@Composable
private fun submitting(submit: () -> Unit): () -> Unit {
  val inputs = windowInputs()
  val scope = rememberCoroutineScope()
  return {
    submit()
    scope.launch { inputs.callFirst() }
  }
}

/** A form's button, whose [submit] leads to the first input it finds wrong. */
@Composable
private fun submitButton(submit: () -> Unit): () -> Unit {
  val inputs = windowInputs()
  DisposableEffect(inputs) {
    inputs.buttons++
    onDispose { inputs.buttons-- }
  }
  return submitting(submit)
}

/** A text field under its label, over its error. [prose] is written with capitals and corrections. */
@Composable
fun TextInput(
  label: String,
  value: String,
  onValueChange: (String) -> Unit,
  placeholder: String,
  error: Phrase? = null,
  required: Boolean = false,
  keyboard: KeyboardType = KeyboardType.Text,
  modifier: Modifier = Modifier,
  onNext: (() -> Unit)? = null,
  onDone: (() -> Unit)? = null,
  labelSize: TextUnit = 16.sp,
  size: TextUnit = 16.sp,
  minLines: Int = 1,
  prose: Boolean = false,
) {
  val anchor = remember { Anchor() }
  val inputs = windowInputs()
  if (error != null) {
    DisposableEffect(inputs) {
      inputs.wrong += anchor
      onDispose { inputs.wrong -= anchor }
    }
  }
  Column(Modifier.fillMaxWidth().anchored(anchor)) {
    Row {
      Text(label.uppercase(), size = labelSize)
      if (required) Text("*", Modifier.padding(start = 3.dp), color = Color.Red)
    }
    TextBox(
      label,
      value,
      onValueChange,
      placeholder,
      modifier.focusRequester(anchor.focus),
      keyboard,
      onNext,
      onDone?.let { submitting(it) },
      size,
      minLines,
      prose = prose,
    )
    if (error != null) InputError(error)
  }
}

/** A text field, which [label] names to a screen reader. One of several [minLines] stays that tall and scrolls. */
@Composable
fun TextBox(
  label: String,
  value: String,
  onValueChange: (String) -> Unit,
  placeholder: String = "",
  modifier: Modifier = Modifier,
  keyboard: KeyboardType = KeyboardType.Text,
  onNext: (() -> Unit)? = null,
  onDone: (() -> Unit)? = null,
  size: TextUnit = 16.sp,
  minLines: Int = 1,
  enabled: Boolean = true,
  prose: Boolean = false,
) {
  val interaction = remember { MutableInteractionSource() }
  val focused by interaction.collectIsFocusedAsState()
  val password = keyboard == KeyboardType.Password
  BasicTextField(
    value,
    onValueChange,
    modifier.fillMaxWidth().padding(vertical = 4.dp).semantics { contentDescription = label },
    textStyle = textStyle(size, if (enabled) Colors.inputText else Colors.inputTextDisabled),
    cursorBrush = SolidColor(Colors.inputText),
    singleLine = minLines == 1,
    minLines = minLines,
    maxLines = minLines,
    enabled = enabled,
    interactionSource = interaction,
    visualTransformation =
      if (password) PasswordVisualTransformation() else VisualTransformation.None,
    keyboardOptions =
      KeyboardOptions(
        if (prose) KeyboardCapitalization.Sentences else KeyboardCapitalization.None,
        prose,
        keyboard,
        when {
          minLines > 1 -> ImeAction.Default
          onDone != null -> ImeAction.Done
          else -> ImeAction.Next
        },
      ),
    keyboardActions = KeyboardActions(onDone = onDone?.let { { it() } }, onNext = onNext?.let { { it() } }),
    decorationBox = { field ->
      Box(
        Modifier.clip(inputShape)
          .background(if (!enabled) Colors.inputDisabled else if (focused) Colors.inputFocus else Colors.input)
          .border(1.dp, inset, inputShape)
          .padding(horizontal = 12.8.dp, vertical = 8.dp)
      ) {
        if (value.isEmpty()) Text(placeholder, size = size, color = Colors.inputPlaceholder, maxLines = 1)
        field()
      }
    },
  )
}

@Composable
fun InputError(message: Phrase) {
  Row(
    Modifier.fillMaxWidth()
      .clip(inputShape)
      .background(Colors.error)
      .border(1.dp, Colors.errorBorder, inputShape)
      .padding(9.dp),
    horizontalArrangement = Arrangement.spacedBy(8.dp),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    Image(Icons.alert, null, Modifier.size(20.8.dp))
    Text(tr(message).replaceFirstChar(Char::uppercase), color = Color.White)
  }
}

@Composable
fun ToggleInput(label: String, checked: Boolean, onChange: (Boolean) -> Unit) =
  Row(
    Modifier.fillMaxWidth().toggleable(checked, null, null, role = Role.Switch, onValueChange = onChange),
    horizontalArrangement = Arrangement.SpaceBetween,
  ) {
    Text(label.uppercase())
    Switch(checked)
  }

/** A toggle's switch, which its row works. */
@Composable
fun Switch(checked: Boolean) {
  val thumb by animateDpAsState(if (checked) 16.dp else 0.dp, tween(250))
  val shape = RoundedCornerShape(8.dp)
  Box(
    Modifier.padding(top = 3.2.dp)
      .size(32.dp, 16.dp)
      .clip(shape)
      .background(if (checked) Colors.toggleOn else Colors.toggleOff)
      .border(1.dp, inset, shape)
  ) {
    Box(Modifier.offset(x = thumb).size(16.dp).clip(shape).background(Colors.toggleThumb))
  }
}

/** Whether a button is one of a form's. */
private val LocalSubmits = staticCompositionLocalOf { false }

/** A form's buttons. */
@Composable
fun ButtonSet(content: @Composable RowScope.() -> Unit) =
  CompositionLocalProvider(LocalSubmits provides true) {
    Row(
      Modifier.fillMaxWidth(),
      Arrangement.spacedBy(16.dp, Alignment.End),
      Alignment.CenterVertically,
      content,
    )
  }

@Composable
fun PrimaryButton(label: String, onClick: () -> Unit) =
  Text(
    label,
    Modifier.padding(vertical = 4.dp)
      .clip(inputShape)
      .background(Colors.buttonPrimary)
      .clickable(role = Role.Button, onClick = if (LocalSubmits.current) submitButton(onClick) else onClick)
      .padding(horizontal = 12.8.dp, vertical = 8.dp),
    color = Colors.inputText,
  )

/** A button as wide as its form. */
@Composable
fun FormButton(label: String, color: Color, enabled: Boolean, onClick: () -> Unit) =
  Text(
    label,
    Modifier.fillMaxWidth()
      .padding(vertical = 4.dp)
      .alpha(if (enabled) 1f else 0.5f)
      .clip(inputShape)
      .background(color)
      .clickable(enabled, role = Role.Button, onClick = submitButton(onClick))
      .padding(horizontal = 12.8.dp, vertical = 8.dp),
    color = Colors.inputText,
    align = TextAlign.Center,
  )

@Composable
fun Link(label: String, onClick: () -> Unit) =
  Text(label, Modifier.clickable(role = Role.Button, onClick = onClick), color = Colors.link)

@Composable
fun Icon(icon: androidx.compose.ui.graphics.vector.ImageVector, modifier: Modifier, tint: Color = Colors.text) =
  Image(icon, null, modifier, colorFilter = ColorFilter.tint(tint))
