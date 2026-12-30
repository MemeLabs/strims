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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.Phrase

private val inputShape = RoundedCornerShape(4.dp)
private val inset = Color.Black.copy(alpha = 0.25f)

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
) {
  Column(Modifier.fillMaxWidth()) {
    Row {
      Text(label.uppercase(), size = labelSize)
      if (required) Text("*", Modifier.padding(start = 3.dp), color = Color.Red)
    }
    TextBox(label, value, onValueChange, placeholder, modifier, keyboard, onNext, onDone, size, minLines)
    if (error != null) InputError(error)
  }
}

/** A text field, which [label] names to a screen reader. */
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
    enabled = enabled,
    interactionSource = interaction,
    visualTransformation =
      if (password) PasswordVisualTransformation() else VisualTransformation.None,
    keyboardOptions =
      KeyboardOptions(
        KeyboardCapitalization.None,
        false,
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

/** One of [options], picked from a menu that drops from the field. */
@Composable
fun <T> SelectInput(
  label: String,
  value: T,
  options: List<Pair<T, String>>,
  onChange: (T) -> Unit,
  size: TextUnit = 16.sp,
) =
  Column(Modifier.fillMaxWidth()) {
    Text(label.uppercase(), size = size)
    SelectBox(label, value, options, onChange, size)
  }

/** A [SelectInput]'s field, showing [placeholder] while [value] is none of [options]. */
@Composable
fun <T> SelectBox(
  label: String,
  value: T,
  options: List<Pair<T, String>>,
  onChange: (T) -> Unit,
  size: TextUnit = 16.sp,
  placeholder: String = "",
) {
  var open by remember { mutableStateOf(false) }
  var field by remember { mutableStateOf(IntSize.Zero) }
  val selected = options.find { it.first == value }?.second
  Box(Modifier.onSizeChanged { field = it }) {
    Row(
      Modifier.fillMaxWidth()
        .clip(inputShape)
        .background(Colors.input)
        .border(1.dp, inset, inputShape)
        .semantics { contentDescription = label }
        .clickable(role = Role.DropdownList) { open = true }
        .padding(horizontal = 10.dp, vertical = 10.dp),
      Arrangement.SpaceBetween,
      Alignment.CenterVertically,
    ) {
      Text(
        selected ?: placeholder,
        Modifier.weight(1f),
        size,
        if (selected == null) Colors.inputPlaceholder else Colors.inputText,
        maxLines = 1,
      )
      Icon(Icons.chevronDown, Modifier.size(18.dp))
    }
    if (open) {
      Popup(
        offset = IntOffset(0, field.height),
        onDismissRequest = { open = false },
        properties = PopupProperties(focusable = true),
      ) {
        Column(
          Modifier.width(with(LocalDensity.current) { field.width.toDp() })
            .shadow(6.dp, inputShape)
            .background(Colors.input, inputShape)
            .heightIn(max = 300.dp)
            .verticalScroll(rememberScrollState())
        ) {
          for ((option, name) in options) {
            Text(
              name,
              Modifier.fillMaxWidth()
                .background(if (option == value) Colors.inputFocus else Colors.input)
                .clickable(role = Role.Button) {
                  open = false
                  onChange(option)
                }
                .padding(horizontal = 10.dp, vertical = 12.dp),
              size,
              Colors.inputText,
            )
          }
        }
      }
    }
  }
}

@Composable
fun ButtonSet(content: @Composable RowScope.() -> Unit) =
  Row(
    Modifier.fillMaxWidth(),
    Arrangement.spacedBy(16.dp, Alignment.End),
    Alignment.CenterVertically,
    content,
  )

@Composable
fun PrimaryButton(label: String, onClick: () -> Unit) =
  Text(
    label,
    Modifier.padding(vertical = 4.dp)
      .clip(inputShape)
      .background(Colors.buttonPrimary)
      .clickable(role = Role.Button, onClick = onClick)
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
      .clickable(enabled, role = Role.Button, onClick = onClick)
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
