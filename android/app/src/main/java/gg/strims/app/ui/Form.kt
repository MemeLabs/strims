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
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp

private val inputShape = RoundedCornerShape(4.dp)
private val inset = Color.Black.copy(alpha = 0.25f)

@Composable
fun TextInput(
  label: String,
  value: String,
  onValueChange: (String) -> Unit,
  placeholder: String,
  error: String? = null,
  required: Boolean = false,
  keyboard: KeyboardType = KeyboardType.Text,
  modifier: Modifier = Modifier,
  onNext: (() -> Unit)? = null,
  onDone: (() -> Unit)? = null,
) {
  val interaction = remember { MutableInteractionSource() }
  val focused by interaction.collectIsFocusedAsState()
  val password = keyboard == KeyboardType.Password
  Column(Modifier.fillMaxWidth()) {
    Row {
      Text(label.uppercase())
      if (required) Text("*", Modifier.padding(start = 3.dp), color = Color.Red)
    }
    BasicTextField(
      value,
      onValueChange,
      modifier.fillMaxWidth().padding(vertical = 4.dp).semantics { contentDescription = label },
      textStyle = textStyle(color = Colors.inputText),
      cursorBrush = SolidColor(Colors.inputText),
      singleLine = true,
      interactionSource = interaction,
      visualTransformation =
        if (password) PasswordVisualTransformation() else VisualTransformation.None,
      keyboardOptions =
        KeyboardOptions(
          KeyboardCapitalization.None,
          false,
          keyboard,
          if (onDone != null) ImeAction.Done else ImeAction.Next,
        ),
      keyboardActions = KeyboardActions(onDone = onDone?.let { { it() } }, onNext = onNext?.let { { it() } }),
      decorationBox = { field ->
        Box(
          Modifier.clip(inputShape)
            .background(if (focused) Colors.inputFocus else Colors.input)
            .border(1.dp, inset, inputShape)
            .padding(horizontal = 12.8.dp, vertical = 8.dp)
        ) {
          if (value.isEmpty()) Text(placeholder, color = Colors.inputPlaceholder, maxLines = 1)
          field()
        }
      },
    )
    if (error != null) InputError(error)
  }
}

@Composable
fun InputError(message: String) {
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
    Text(message.replaceFirstChar(Char::uppercase), color = Color.White)
  }
}

@Composable
fun ToggleInput(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
  val thumb by animateDpAsState(if (checked) 16.dp else 0.dp, tween(250))
  val shape = RoundedCornerShape(8.dp)
  Row(
    Modifier.fillMaxWidth().toggleable(checked, null, null, role = Role.Switch, onValueChange = onChange),
    horizontalArrangement = Arrangement.SpaceBetween,
  ) {
    Text(label.uppercase())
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

@Composable
fun Link(label: String, onClick: () -> Unit) =
  Text(label, Modifier.clickable(role = Role.Button, onClick = onClick), color = Colors.link)

@Composable
fun Icon(icon: androidx.compose.ui.graphics.vector.ImageVector, modifier: Modifier, tint: Color = Colors.text) =
  Image(icon, null, modifier, colorFilter = ColorFilter.tint(tint))
