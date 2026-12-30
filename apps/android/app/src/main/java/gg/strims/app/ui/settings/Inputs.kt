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
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.session.root
import gg.strims.app.ui.Anchor
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.InputError
import gg.strims.app.ui.SelectBox
import gg.strims.app.ui.Switch
import gg.strims.app.ui.TagBox
import gg.strims.app.ui.Text
import gg.strims.app.ui.TextBox
import gg.strims.app.ui.anchored
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.readIcon
import gg.strims.app.ui.textStyle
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
  CompositionLocalProvider(LocalForm provides form) { content() }
}

private val LABEL_WIDTH = 200.dp

@Composable
internal fun LabelRow(
  label: String,
  required: Boolean = false,
  description: String? = null,
  error: Phrase? = null,
  anchor: Anchor? = null,
  content: @Composable () -> Unit,
) {
  val row = if (anchor == null) groupRow else Modifier.anchored(anchor).then(groupRow)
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
    Row(row) {
      caption(Modifier.width(LABEL_WIDTH))
      Column(Modifier.weight(1f)) { body() }
    }
  } else {
    Column(row) {
      caption(Modifier)
      body()
    }
  }
}

/** A text field. [prose] is written with capitals and corrections. */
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
  prose: Boolean = false,
) {
  val form = LocalForm.current
  SideEffect { field.enabled = enabled }
  if (form != null) {
    DisposableEffect(form, field, enabled) { onDispose { form.placeText(field, null) } }
  }
  val modifier =
    if (form == null || !enabled) Modifier
    else
      Modifier.onGloballyPositioned { form.placeText(field, it) }
        .onPreviewKeyEvent {
          val enters = minLines == 1 && it.type == KeyEventType.KeyDown && it.key in enterKeys
          if (enters) form.press()
          enters
        }
  LabelRow(label, required, description, field.error, field.anchor) {
    TextBox(
      label,
      field.value,
      { field.value = it },
      placeholder,
      modifier.focusRequester(field.anchor.focus).onLeave(field),
      keyboard,
      onNext = form?.let { { it.next(field) } },
      onDone = form?.takeIf { it.lastText == field }?.let { it::press },
      minLines = minLines,
      enabled = enabled,
      prose = prose,
    )
  }
}

private val enterKeys = setOf(Key.Enter, Key.NumPadEnter)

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
) {
  val wide = LocalWide.current
  Column(
    Modifier.toggleable(checked, enabled, Role.Switch, onValueChange = onChange)
      .then(groupRow)
      .alpha(if (enabled) 1f else 0.5f)
  ) {
    Row(Modifier.fillMaxWidth().heightIn(min = 32.dp), verticalAlignment = Alignment.CenterVertically) {
      Text(label.uppercase(), if (wide) Modifier.width(LABEL_WIDTH) else Modifier.weight(1f), 12.8.sp)
      Switch(checked)
    }
    if (description != null) {
      Text(description, Modifier.padding(start = if (wide) LABEL_WIDTH else 0.dp).padding(vertical = 8.dp), 12.8.sp)
    }
  }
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
  searchable: Boolean = true,
  loading: Boolean = false,
  initiallyOpen: Boolean = false,
) =
  LabelRow(label, required, error = field.error, anchor = field.anchor) {
    SelectBox(
      label,
      field.value,
      options,
      { field.value = it },
      placeholder = placeholder,
      searchable = searchable,
      loading = loading,
      modifier = Modifier.focusRequester(field.anchor.focus),
      onLeave = field::leave,
      initiallyOpen = initiallyOpen,
    )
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
    loading = networks.loading,
  )
}

/** Words of one's own or of [options]. */
@Composable
internal fun TagsRow(
  label: String,
  field: Tags,
  options: List<String> = emptyList(),
  loading: Boolean = false,
  initiallyOpen: Boolean = false,
) =
  LabelRow(label, error = field.error, anchor = field.anchor) {
    TagBox(
      label,
      field.value,
      { field.value = it },
      field.typed,
      { field.typed = it },
      options,
      loading,
      Modifier.focusRequester(field.anchor.focus),
      field::leave,
      initiallyOpen,
    )
  }

/** What finds the rows that hold a text, as it's typed. */
@Composable
internal fun SearchBox(label: String, value: String, onChange: (String) -> Unit, modifier: Modifier = Modifier) {
  val focus = LocalFocusManager.current
  BasicTextField(
    value,
    onChange,
    modifier.widthIn(max = 200.dp).fillMaxWidth().semantics { contentDescription = label },
    textStyle = textStyle(color = Colors.inputText),
    cursorBrush = SolidColor(Colors.inputText),
    singleLine = true,
    keyboardOptions =
      KeyboardOptions(KeyboardCapitalization.None, false, KeyboardType.Text, ImeAction.Search),
    keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
    decorationBox = { text ->
      val shape = RoundedCornerShape(4.dp)
      Row(
        Modifier.height(32.dp).background(Colors.input, shape).border(1.dp, Colors.controlBorder, shape),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Box(Modifier.weight(1f).padding(start = 6.4.dp)) {
          if (value.isEmpty()) Text(tr(R.string.common_search), color = Colors.inputPlaceholder, maxLines = 1)
          text()
        }
        if (value.isNotEmpty()) {
          Icon(
            Icons.close,
            Modifier.clickable(role = Role.Button) { onChange("") }
              .describedAs(R.string.common_clear)
              .padding(8.dp)
              .size(16.dp),
          )
        }
        Icon(Icons.search, Modifier.padding(end = 6.4.dp).size(16.dp))
      }
    },
  )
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
  LabelRow(label, required = true, anchor = field.anchor) {
    (field.error ?: refused)?.let { InputError(it) }
    Column(
      Modifier.size(128.dp)
        .focusRequester(field.anchor.focus)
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

/** The uint32 a field says; blank is 0. */
internal val Field<String>.number: Int
  get() = value.trim().toUIntOrNull()?.toInt() ?: 0

internal fun wholeNumber(range: LongRange): (String) -> Phrase? = {
  if (it.isBlank() || it.trim().toLongOrNull() in range) null else Phrase(R.string.settings_form_wholeNumber)
}

/** Pictures take longer to send than most calls. */
internal val IMAGE_TIMEOUT = 60.seconds
