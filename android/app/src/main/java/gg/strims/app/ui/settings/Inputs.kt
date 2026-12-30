// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.session.root
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.InputError
import gg.strims.app.ui.SelectBox
import gg.strims.app.ui.Switch
import gg.strims.app.ui.Text
import gg.strims.app.ui.TextBox
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.readIcon
import gg.strims.app.ui.tr
import gg.strims.type.Image
import java.io.IOException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.launch
import okio.ByteString

/** A form's rows under the last failure to send it. */
@Composable
internal fun FormGroup(form: Form, content: @Composable ColumnScope.() -> Unit) = Group {
  form.error?.let { InputError(it) }
  content()
}

@Composable
internal fun LabelRow(
  label: String,
  required: Boolean = false,
  description: String? = null,
  error: Phrase? = null,
  content: @Composable () -> Unit,
) {
  val caption: @Composable (Modifier) -> Unit = { modifier ->
    Row(modifier.heightIn(min = 32.dp), verticalAlignment = Alignment.CenterVertically) {
      Text(label.uppercase(), size = 12.8.sp)
      if (required) Text("*", Modifier.padding(start = 3.dp), color = Color.Red)
    }
  }
  val body = @Composable {
    content()
    if (error != null) InputError(error)
    if (description != null) Text(description, Modifier.padding(vertical = 8.dp), 12.8.sp)
  }
  if (LocalWide.current) {
    Row(groupRow) {
      caption(Modifier.width(200.dp))
      Column(Modifier.weight(1f)) { body() }
    }
  } else {
    Column(groupRow) {
      caption(Modifier)
      body()
    }
  }
}

@Composable
internal fun TextRow(
  label: String,
  field: Field<String>,
  placeholder: String = "",
  required: Boolean = false,
  description: String? = null,
  keyboard: KeyboardType = KeyboardType.Text,
  minLines: Int = 1,
  enabled: Boolean = true,
) =
  LabelRow(label, required, description, field.error) {
    TextBox(
      label,
      field.value,
      { field.value = it },
      placeholder,
      Modifier.onLeave(field),
      keyboard,
      minLines = minLines,
      enabled = enabled,
    )
  }

/** A text field that takes whole numbers. */
@Composable
internal fun NumberRow(
  label: String,
  field: Field<String>,
  placeholder: String = "",
  required: Boolean = false,
  description: String? = null,
  enabled: Boolean = true,
) = TextRow(label, field, placeholder, required, description, KeyboardType.Number, enabled = enabled)

/** Checks [field] once its input loses the focus it had. */
@Composable
private fun Modifier.onLeave(field: Field<*>): Modifier {
  val focused = remember { booleanArrayOf(false) }
  return onFocusChanged {
    if (focused[0] && !it.isFocused) field.leave()
    focused[0] = it.isFocused
  }
}

@Composable
internal fun ToggleRow(
  label: String,
  checked: Boolean,
  onChange: (Boolean) -> Unit,
  description: String? = null,
  enabled: Boolean = true,
) =
  Column(
    Modifier.toggleable(checked, enabled, Role.Switch, onValueChange = onChange)
      .then(groupRow)
      .alpha(if (enabled) 1f else 0.5f)
  ) {
    Row(Modifier.fillMaxWidth().heightIn(min = 32.dp), Arrangement.SpaceBetween, Alignment.CenterVertically) {
      Text(label.uppercase(), Modifier.weight(1f), 12.8.sp)
      Switch(checked)
    }
    if (description != null) Text(description, Modifier.padding(vertical = 8.dp), 12.8.sp)
  }

@Composable
internal fun ToggleRow(label: String, field: Field<Boolean>, description: String? = null, enabled: Boolean = true) =
  ToggleRow(label, field.value, { field.value = it }, description, enabled)

@Composable
internal fun <T> SelectRow(
  label: String,
  field: Field<T>,
  options: List<Pair<T, String>>,
  placeholder: String = "",
  required: Boolean = false,
) =
  LabelRow(label, required, error = field.error) {
    SelectBox(label, field.value, options, { field.value = it }, placeholder = placeholder)
  }

/** One of the profile's networks, by its key. */
@Composable
internal fun NetworkRow(settings: Settings, label: String, field: Field<ByteString?>, allowNone: Boolean = false) {
  val networks = loaded { settings.frontend.networks.list().networks.mapNotNull { it.root()?.run { key to subject } } }
  val none = if (allowNone) listOf(ByteString.EMPTY to tr(R.string.common_none)) else emptyList()
  SelectRow(
    label,
    field,
    none + networks.value.orEmpty(),
    tr(R.string.settings_form_networkPlaceholder),
    required = !allowNone,
  )
}

/** Words of one's own or of [options]. */
@Composable
internal fun TagsRow(label: String, field: Field<List<String>>, options: List<String> = emptyList()) {
  var text by remember { mutableStateOf("") }
  var focused by remember { mutableStateOf(false) }
  val add = { tag: String ->
    if (tag.isNotBlank() && tag.trim() !in field.value) field.value += tag.trim()
    text = ""
  }
  LabelRow(label) {
    if (field.value.isNotEmpty()) {
      FlowRow(
        Modifier.padding(vertical = 4.dp),
        Arrangement.spacedBy(6.4.dp),
        Arrangement.spacedBy(6.4.dp),
      ) {
        for (tag in field.value) {
          Row(
            Modifier.background(Colors.selectItem, RoundedCornerShape(2.dp))
              .clickable(role = Role.Button) { field.value -= tag }
              .describedAs(R.string.common_remove, "name" to tag)
              .padding(8.dp),
            Arrangement.spacedBy(6.4.dp),
            Alignment.CenterVertically,
          ) {
            Text(tag, size = 13.6.sp, color = Colors.inputText)
            Icon(Icons.close, Modifier.size(14.dp))
          }
        }
      }
    }
    TextBox(
      label,
      text,
      { if (it.endsWith(",")) add(it.dropLast(1)) else text = it },
      tr(R.string.common_add),
      Modifier.onFocusChanged {
        if (focused && !it.isFocused) add(text)
        focused = it.isFocused
      },
      onDone = { add(text) },
    )
    val offered = options.filter { it !in field.value && it.contains(text.trim(), ignoreCase = true) }.take(8)
    if (focused && offered.isNotEmpty()) {
      Column(Modifier.fillMaxWidth().background(Colors.input, RoundedCornerShape(4.dp))) {
        for (option in offered) {
          Text(
            option,
            Modifier.fillMaxWidth().clickable(role = Role.Button) { add(option) }.padding(10.dp, 12.dp),
            color = Colors.inputText,
          )
        }
      }
    }
  }
}

/** A picture, picked from the phone's and made ready by [read]. */
@Composable
internal fun ImageRow(
  label: String,
  field: Field<Image?>,
  read: suspend (Context, Uri) -> Image = { context, uri -> readIcon(context, uri) },
) {
  val context = LocalContext.current
  val scope = rememberCoroutineScope()
  var refused by remember { mutableStateOf<Phrase?>(null) }
  val picker =
    rememberLauncherForActivityResult(PickVisualMedia()) { uri ->
      if (uri != null) {
        scope.launch {
          refused =
            try {
              field.value = read(context, uri)
              null
            } catch (e: IOException) {
              e.phrase(R.string.common_imageUnreadable)
            }
        }
      }
    }
  LabelRow(label, required = true, error = field.error ?: refused) {
    Column(
      Modifier.size(128.dp)
        .semantics { contentDescription = label }
        .clickable(role = Role.Button) { picker.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly)) },
      Arrangement.Center,
      Alignment.CenterHorizontally,
    ) {
      val image = field.value
      if (image == null) {
        Icon(Icons.addPhoto, Modifier.size(30.dp))
        Text(tr(R.string.common_upload).uppercase(), size = 12.8.sp, color = Colors.inputText)
      } else {
        val data = remember(image) { image.data_.toByteArray() }
        AsyncImage(data, null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
      }
    }
  }
}

internal fun picture(@StringRes message: Int = R.string.settings_form_imageRequired): (Image?) -> Phrase? = {
  if (it == null) Phrase(message) else null
}

internal val networkRequired: (ByteString?) -> Phrase? = {
  if (it == null) Phrase(R.string.settings_form_networkRequired) else null
}

/** The whole number a field says; blank is 0. */
internal val Field<String>.number: Int
  get() = value.trim().toIntOrNull() ?: 0

internal fun wholeNumber(range: LongRange): (String) -> Phrase? = {
  if (it.isBlank() || it.trim().toLongOrNull() in range) null else Phrase(R.string.settings_form_wholeNumber)
}

/** Pictures take longer to send than most calls. */
internal val IMAGE_TIMEOUT = 60.seconds
