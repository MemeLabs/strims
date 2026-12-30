// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.os.SystemClock
import android.view.accessibility.AccessibilityManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionOnScreen
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.R
import java.text.Normalizer
import kotlin.math.roundToInt

private val MENU_HEIGHT = 300.dp

/** One of [options], picked from a menu that drops from the field; [searchable], what's typed there narrows it. */
@Composable
fun <T> SelectInput(
  label: String,
  value: T,
  options: List<Pair<T, String>>,
  onChange: (T) -> Unit,
  size: TextUnit = 16.sp,
  searchable: Boolean = false,
) =
  Column(Modifier.fillMaxWidth()) {
    Text(label.uppercase(), size = size)
    SelectBox(label, value, options, onChange, size, searchable = searchable)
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
  searchable: Boolean = true,
  loading: Boolean = false,
  modifier: Modifier = Modifier,
  onLeave: () -> Unit = {},
  initiallyOpen: Boolean = false,
) {
  val menu = remember { MenuState(initiallyOpen) }
  // A screen reader reads the menu only once it has the focus, which the text typed in would keep.
  val searches = searchable && !touchExploration()
  var query by remember { mutableStateOf("") }
  val focus = LocalFocusManager.current
  val selected = options.find { it.first == value }?.second
  val found = if (searches) options.filter { it.second.matches(query) } else options
  val leave = {
    if (menu.open) {
      menu.open = false
      query = ""
      onLeave()
    }
  }
  val close = {
    leave()
    if (searches) focus.clearFocus()
  }
  val pick = { i: Int ->
    onChange(found[i].first)
    close()
  }
  val shown = selected ?: placeholder
  Box(Modifier.menuField(menu)) {
    Row(
      modifier
        .fillMaxWidth()
        .field()
        .semantics {
          contentDescription = label
          stateDescription = shown
        }
        .clickable(role = Role.DropdownList) { if (menu.open) close() else menu.tap() }
        .padding(vertical = 2.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      val color = if (selected == null) Colors.inputPlaceholder else Colors.inputText
      if (menu.open && searches) {
        val typing = remember { FocusRequester() }
        var focused by remember { mutableStateOf(false) }
        LaunchedEffect(Unit) { typing.requestFocus() }
        BasicTextField(
          query,
          { query = it },
          Modifier.weight(1f)
            .padding(horizontal = 10.dp, vertical = 8.dp)
            .focusRequester(typing)
            .onFocusChanged {
              if (focused && !it.isFocused) leave()
              focused = it.isFocused
            }
            .semantics { contentDescription = label },
          textStyle = textStyle(size, Colors.inputText),
          cursorBrush = SolidColor(Colors.inputText),
          singleLine = true,
          keyboardOptions = plainKeyboard,
          keyboardActions = KeyboardActions(onDone = { if (query.isBlank() || found.isEmpty()) close() else pick(0) }),
          decorationBox = {
            if (query.isEmpty()) Text(shown, size = size, color = color, maxLines = 1)
            it()
          },
        )
      } else {
        Text(shown, Modifier.weight(1f).padding(horizontal = 10.dp, vertical = 8.dp), size, color, maxLines = 1)
      }
      Icon(Icons.chevronDown, Modifier.padding(horizontal = 8.dp).size(18.dp))
    }
    if (menu.open) {
      val chosen = if (query.isBlank()) found.indexOfFirst { it.first == value } else 0
      // A menu that is typed in leaves the keyboard to its field.
      OptionMenu(found.map { it.second }, chosen, loading, size, menu, !searches, close, pick)
    }
  }
}

/** Words picked from [options] or made up, each in the field until its cross is tapped. */
@Composable
fun TagBox(
  label: String,
  tags: List<String>,
  onChange: (List<String>) -> Unit,
  typed: String,
  onType: (String) -> Unit,
  options: List<String> = emptyList(),
  loading: Boolean = false,
  modifier: Modifier = Modifier,
  onLeave: () -> Unit = {},
  initiallyOpen: Boolean = false,
) {
  val menu = remember { MenuState(initiallyOpen) }
  val typing = remember { FocusRequester() }
  val presses = remember { MutableInteractionSource() }
  var focused by remember { mutableStateOf(false) }
  val word = typed.trim()
  // A menu that opened by itself would take a screen reader from the text, so there the arrow opens it.
  val explores = touchExploration()
  val open = { menu.open = !explores }
  val offered = options.filter { it !in tags && it.matches(word) }
  val creates = word.isNotEmpty() && (options + tags).none { it.equals(word, ignoreCase = true) }
  val pick = { i: Int ->
    onChange(tags + (offered.getOrNull(i) ?: word))
    onType("")
    menu.open = false
  }
  LaunchedEffect(presses, explores) {
    presses.interactions.collect { if (it is PressInteraction.Release) open() }
  }
  if (initiallyOpen) LaunchedEffect(Unit) { typing.requestFocus() }
  Box(Modifier.menuField(menu)) {
    Row(
      Modifier.fillMaxWidth()
        .field()
        // Not clickable, which a screen reader would stop at beside the text field.
        .pointerInput(menu, explores) {
          detectTapGestures {
            if (!explores) menu.tap()
            typing.requestFocus()
          }
        }
        .padding(vertical = 2.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      FlowRow(
        Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 2.dp),
        Arrangement.spacedBy(4.dp),
        Arrangement.spacedBy(4.dp),
        Alignment.CenterVertically,
      ) {
        for (tag in tags) key(tag) { Tag(tag) { onChange(tags - tag) } }
        BasicTextField(
          typed,
          {
            onType(it)
            open()
          },
          modifier
            .weight(1f)
            .widthIn(min = 60.dp)
            .padding(horizontal = 2.dp, vertical = 5.dp)
            .focusRequester(typing)
            .onFocusChanged {
              if (it.isFocused) {
                open()
              } else if (focused) {
                menu.open = false
                onType("")
                onLeave()
              }
              focused = it.isFocused
            }
            .onPreviewKeyEvent {
              val erases = it.key == Key.Backspace && it.type == KeyEventType.KeyDown && typed.isEmpty() && tags.isNotEmpty()
              if (erases) onChange(tags.dropLast(1))
              erases
            }
            .semantics { contentDescription = label },
          textStyle = textStyle(color = Colors.inputText),
          cursorBrush = SolidColor(Colors.inputText),
          singleLine = true,
          interactionSource = presses,
          keyboardOptions = plainKeyboard,
          keyboardActions =
            KeyboardActions(
              onDone = {
                if (word.isEmpty()) defaultKeyboardAction(ImeAction.Done)
                else if (explores) menu.open = true
                else if (creates || offered.isNotEmpty()) pick(0)
              }
            ),
        )
      }
      if (tags.isNotEmpty()) {
        Icon(
          Icons.close,
          Modifier.clickable(role = Role.Button) { onChange(emptyList()) }
            .describedAs(R.string.common_clear)
            .padding(8.dp)
            .size(18.dp),
        )
      }
      val opens =
        if (!explores) Modifier
        else Modifier.clickable(role = Role.DropdownList) { menu.open = true }.describedAs(R.string.common_showOptions)
      Icon(Icons.chevronDown, opens.padding(horizontal = 8.dp).size(18.dp))
    }
    if (menu.open) {
      val names = if (creates) offered + tr(R.string.common_createOption, "name" to word) else offered
      OptionMenu(names, if (word.isEmpty()) -1 else 0, loading, 16.sp, menu, explores, { menu.open = false }, pick)
    }
  }
}

@Composable
private fun Tag(name: String, onRemove: () -> Unit) =
  Row(
    Modifier.clip(RoundedCornerShape(2.dp)).background(Colors.selectItem),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    Text(
      name,
      Modifier.weight(1f, fill = false).padding(start = 6.dp, top = 4.dp, bottom = 4.dp),
      13.6.sp,
      Colors.inputText,
      maxLines = 1,
    )
    Icon(
      Icons.close,
      Modifier.clickable(role = Role.Button, onClick = onRemove)
        .describedAs(R.string.common_remove, "name" to name)
        .padding(horizontal = 8.dp, vertical = 5.dp)
        .size(14.dp),
    )
  }

/** A menu's field, with a line before its arrow. */
private fun Modifier.field() =
  padding(vertical = 4.dp).clip(inputShape).background(Colors.input).border(1.dp, inset, inputShape).drawBehind {
    val x = size.width - 34.dp.toPx()
    drawLine(Colors.inputTextDisabled, Offset(x, 8.dp.toPx()), Offset(x, size.height - 8.dp.toPx()), 1.dp.toPx())
  }

private val plainKeyboard =
  KeyboardOptions(KeyboardCapitalization.None, false, KeyboardType.Text, ImeAction.Done)

private val accents = Regex("\\p{Mn}+")

private fun String.plain() = Normalizer.normalize(this, Normalizer.Form.NFD).replace(accents, "")

/** Whether [query] is part of this, but for case and accents. */
private fun String.matches(query: String) = plain().contains(query.trim().plain(), ignoreCase = true)

/** A field's menu, and where on the screen the field is. */
@Stable
private class MenuState(open: Boolean) {
  var open by mutableStateOf(open)
  var field by mutableStateOf(Rect.Zero)
  var pressedAt: Long? = null
  var dismissedAt: Long? = null

  /** Works the menu by a tap on the field, which may have closed it already as one outside the menu. */
  fun tap() {
    val pressed = pressedAt
    val dismissed = dismissedAt
    val closed = pressed != null && dismissed != null && pressed <= dismissed
    pressedAt = null
    open = !open && !closed
  }
}

private fun Modifier.menuField(menu: MenuState) =
  onGloballyPositioned { menu.field = Rect(it.positionOnScreen(), it.size.toSize()) }
    .pointerInput(menu) {
      awaitEachGesture {
        menu.pressedAt = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial).uptimeMillis
      }
    }

/** Drops from its anchor, or rises where it doesn't fit [below] and there's more room [above]. */
private class MenuPosition(private val above: Float, private val below: Float) : PopupPositionProvider {
  override fun calculatePosition(
    anchorBounds: IntRect,
    windowSize: IntSize,
    layoutDirection: LayoutDirection,
    popupContentSize: IntSize,
  ): IntOffset {
    val rises = popupContentSize.height > below && above > below
    return IntOffset(anchorBounds.left, if (rises) anchorBounds.top - popupContentSize.height else anchorBounds.bottom)
  }
}

/** Whether a screen reader reads what is touched, and swipes from each thing to the next. */
@Composable
internal fun touchExploration(): Boolean {
  val manager = LocalContext.current.getSystemService(AccessibilityManager::class.java)
  return produceState(manager.isTouchExplorationEnabled, manager) {
      val listener = AccessibilityManager.TouchExplorationStateChangeListener { value = it }
      manager.addTouchExplorationStateChangeListener(listener)
      awaitDispose { manager.removeTouchExplorationStateChangeListener(listener) }
    }
    .value
}

/** The [names] to pick from, the [chosen] one marked and in view, under or over [menu]'s field. */
@Composable
private fun OptionMenu(
  names: List<String>,
  chosen: Int,
  loading: Boolean,
  size: TextUnit,
  menu: MenuState,
  focusable: Boolean,
  onDismiss: () -> Unit,
  onPick: (Int) -> Unit,
) {
  val density = LocalDensity.current
  val view = LocalView.current
  val keyboard = WindowInsets.ime.getBottom(density)
  // The screen between the system's bars and the keyboard, for a field in a dialog's window too.
  val screen = remember(view, menu.field, keyboard) { android.graphics.Rect().also(view::getWindowVisibleDisplayFrame) }
  val above = menu.field.top - screen.top
  val below = screen.bottom - menu.field.bottom
  if (!focusable) BackHandler(onBack = onDismiss)
  val dismiss = {
    menu.dismissedAt = SystemClock.uptimeMillis()
    onDismiss()
  }
  Popup(remember(above, below) { MenuPosition(above, below) }, dismiss, PopupProperties(focusable = focusable)) {
    val list = rememberLazyListState(chosen.coerceAtLeast(0))
    LaunchedEffect(names, chosen) { list.scrollToItem(chosen.coerceAtLeast(0)) }
    LazyColumn(
      Modifier.width(with(density) { menu.field.width.toDp() })
        .padding(vertical = 4.dp)
        .shadow(6.dp, inputShape)
        .background(Colors.input, inputShape)
        .heightIn(max = with(density) { maxOf(above, below).roundToInt().toDp() - 8.dp }.coerceIn(48.dp, MENU_HEIGHT)),
      list,
    ) {
      if (names.isEmpty()) {
        item {
          Text(
            tr(if (loading) R.string.common_loadingOptions else R.string.common_noOptions),
            Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 12.dp),
            size,
            Colors.inputPlaceholder,
            align = TextAlign.Center,
          )
        }
      }
      itemsIndexed(names) { i, name ->
        Text(
          name,
          Modifier.fillMaxWidth()
            .background(if (i == chosen) Colors.inputFocus else Colors.input)
            .semantics { selected = i == chosen }
            .clickable(role = Role.Button) { onPick(i) }
            .padding(horizontal = 10.dp, vertical = 12.dp),
          size,
          Colors.inputText,
        )
      }
    }
  }
}
