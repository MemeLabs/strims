// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle
import android.text.format.DateFormat
import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.InputError
import gg.strims.app.ui.Text
import gg.strims.app.ui.Toasts
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.tr
import gg.strims.notification.v1.Notification
import java.text.SimpleDateFormat
import java.util.Date

/** Whether labels have a column beside their fields, and tables their lesser columns. */
internal val LocalWide = compositionLocalOf { false }

private val rounded = RoundedCornerShape(5.dp)
private val small = RoundedCornerShape(4.dp)
private val MENU_WIDTH = 48.dp
private val PAGE_WIDTH = 1000.dp

/** A page under its title, which leads [onBack] if anywhere. */
@Composable
internal fun PageColumn(
  title: String,
  onBack: (() -> Unit)?,
  controls: @Composable RowScope.() -> Unit = {},
  content: @Composable ColumnScope.() -> Unit,
) =
  Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp)) {
    TitleBar(title, onBack, controls)
    content()
  }

@Composable
private fun TitleBar(title: String, onBack: (() -> Unit)?, controls: @Composable RowScope.() -> Unit) =
  Row(
    Modifier.widthIn(max = PAGE_WIDTH).fillMaxWidth().padding(bottom = 5.dp).heightIn(min = 40.dp),
    Arrangement.spacedBy(6.4.dp),
    Alignment.CenterVertically,
  ) {
    if (onBack != null) {
      Icon(
        Icons.chevronLeft,
        Modifier.describedAs(R.string.common_back)
          .clip(small)
          .clickable(role = Role.Button, onClick = onBack)
          .padding(8.dp)
          .size(24.dp),
      )
    }
    Text(title, Modifier.semantics { heading() }, maxLines = 1)
    Row(
      Modifier.weight(1f),
      Arrangement.spacedBy(6.4.dp, Alignment.End),
      Alignment.CenterVertically,
      controls,
    )
  }

/** Rows of a form or links, one over another. */
@Composable
internal fun Group(content: @Composable ColumnScope.() -> Unit) =
  Column(
    Modifier.widthIn(max = PAGE_WIDTH)
      .fillMaxWidth()
      .clip(rounded)
      .border(1.dp, Colors.formLabelBorder, rounded),
    content = content,
  )

internal val groupRow = groupRow(Colors.formLabel)

private fun groupRow(background: Color) =
  Modifier.fillMaxWidth().background(background).border(0.5.dp, Colors.formLabelBorder).padding(10.dp)

@Composable
internal fun ForwardLink(title: String, onClick: () -> Unit) =
  Row(
    Modifier.clickable(role = Role.Button, onClick = onClick).then(groupRow),
    Arrangement.SpaceBetween,
    Alignment.CenterVertically,
  ) {
    Text(title)
    Icon(Icons.chevronRight, Modifier.size(28.dp))
  }

@Composable
internal fun Buttons(content: @Composable RowScope.() -> Unit) =
  Row(
    groupRow(Colors.formButtonSet),
    Arrangement.spacedBy(16.dp, Alignment.End),
    Alignment.CenterVertically,
    content,
  )

@Composable
internal fun Button(label: String, enabled: Boolean = true, onClick: () -> Unit) {
  val form = LocalForm.current
  val id = remember { Any() }
  val press by rememberUpdatedState { if (enabled) onClick() }
  if (form != null) DisposableEffect(form) { onDispose { form.placeButton(id, null) } }
  Text(
    label,
    Modifier.onGloballyPositioned { place -> form?.placeButton(id, place) { press() } }
      .padding(vertical = 4.dp)
      .clip(small)
      .background(if (enabled) Colors.input else Colors.inputDisabled)
      .clickable(enabled, role = Role.Button, onClick = onClick)
      .padding(horizontal = 12.8.dp, vertical = 8.dp),
    color = if (enabled) Colors.inputText else Colors.inputTextDisabled,
  )
}

internal class MenuItem(@param:StringRes val label: Int, val divided: Boolean = false, val onClick: () -> Unit)

/** Buttons that drop from [anchor]. */
@Composable
internal fun Menu(items: List<MenuItem>, anchor: @Composable (open: () -> Unit) -> Unit) {
  var open by remember { mutableStateOf(false) }
  var size by remember { mutableStateOf(IntSize.Zero) }
  Box(Modifier.onSizeChanged { size = it }) {
    anchor { open = true }
    if (open) {
      Popup(
        Alignment.TopEnd,
        IntOffset(0, size.height),
        onDismissRequest = { open = false },
        PopupProperties(focusable = true),
      ) {
        Column(
          Modifier.width(IntrinsicSize.Max)
            .shadow(4.dp, small)
            .background(Colors.input, small)
            .border(1.dp, Colors.controlBorder, small)
        ) {
          for (item in items) {
            if (item.divided) Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.tableMenuDivider))
            Text(
              tr(item.label),
              Modifier.fillMaxWidth()
                .clickable(role = Role.Button) {
                  open = false
                  item.onClick()
                }
                .padding(horizontal = 12.dp, vertical = 12.dp),
            )
          }
        }
      }
    }
  }
}

/** A title bar's menu, named [label] or, with null, three dots. */
@Composable
internal fun TitleMenu(label: String?, vararg items: MenuItem) =
  Menu(items.toList()) { open ->
    Box(
      Modifier.height(32.dp)
        .clip(small)
        .background(Colors.input)
        .border(1.dp, Colors.controlBorder, small)
        .then(if (label == null) Modifier.describedAs(R.string.common_actions) else Modifier)
        .clickable(role = Role.Button, onClick = open)
        .padding(horizontal = 10.dp),
      Alignment.Center,
    ) {
      if (label == null) Icon(Icons.more, Modifier.size(16.dp)) else Text(label, maxLines = 1)
    }
  }

/** A table's column, and its share of the width its cells leave. */
internal class TableColumn(@param:StringRes val title: Int, val weight: Float = 1f)

/** A table's columns, each as wide as its widest cell so far. The rows scroll together over those too wide to show. */
@Stable
internal class TableWidths(private val columns: List<TableColumn>) {
  val scroll = ScrollState(0)
  private val needs = mutableStateListOf(*Array(columns.size) { 0 })

  fun need(column: Int, width: Int) {
    if (width > needs[column]) needs[column] = width
  }

  /** The columns' widths in [room] or more. */
  fun fill(room: Int): List<Int> {
    val spare = (room - needs.sum()).coerceAtLeast(0)
    val total = columns.map { it.weight }.sum()
    return columns.mapIndexed { i, column -> needs[i] + (spare * column.weight / total).toInt() }
  }
}

/** A page that is one table, or [onEmpty] when it has no rows. [labels] fill a last column. */
@Composable
internal fun <T : Any> TablePage(
  title: String,
  onBack: (() -> Unit)?,
  rows: Loaded<List<T>>,
  task: Task,
  columns: List<TableColumn>,
  id: (T) -> Long,
  menu: (T) -> List<MenuItem>,
  controls: @Composable RowScope.() -> Unit = {},
  onEmpty: (() -> Unit)? = null,
  shown: (List<T>) -> List<T> = { it },
  lead: (@Composable (T?) -> Unit)? = null,
  onOpen: ((T) -> Unit)? = null,
  labels: ((T) -> List<String>)? = null,
  cells: @Composable (T) -> List<String>,
) {
  val all = rows.value
  val widths = remember(columns.map { it.title }) { TableWidths(columns) }
  LaunchedEffect(all) { if (all?.isEmpty() == true) onEmpty?.invoke() }
  LazyColumn(Modifier.fillMaxSize().padding(horizontal = 20.dp)) {
    item { Box(Modifier.padding(top = 20.dp)) { TitleBar(title, onBack, controls) } }
    item { (rows.error ?: task.error)?.let { InputError(it) } }
    if (all == null || (all.isEmpty() && onEmpty != null)) return@LazyColumn
    val list = shown(all)
    item {
      TableRow(
        columns.map { tr(it.title).uppercase() },
        columns,
        true,
        list.isEmpty(),
        lead = lead?.let { { it(null) } },
        widths = widths,
      )
    }
    itemsIndexed(list, key = { _, row -> id(row) }) { i, row ->
      TableRow(
        cells(row),
        columns,
        header = false,
        last = i == list.lastIndex,
        lead = lead?.let { { it(row) } },
        menu = menu(row),
        onOpen = onOpen?.let { { it(row) } },
        labels = labels?.invoke(row),
        widths = widths,
      )
    }
    item { Box(Modifier.height(20.dp)) }
  }
}

@Composable
internal fun TableRow(
  cells: List<String>,
  columns: List<TableColumn>,
  header: Boolean,
  last: Boolean,
  lead: (@Composable () -> Unit)? = null,
  menu: List<MenuItem> = emptyList(),
  onOpen: (() -> Unit)? = null,
  labels: List<String>? = null,
  widths: TableWidths? = null,
) {
  val top = if (header) 4.dp else 0.dp
  val bottom = if (last) 4.dp else 0.dp
  val shape = RoundedCornerShape(top, top, bottom, bottom)
  Row(
    Modifier.widthIn(max = PAGE_WIDTH)
      .fillMaxWidth()
      .clip(shape)
      .background(if (header) Colors.tableHeader else Colors.table)
      .border(0.5.dp, Colors.tableBorder, shape)
      .then(if (onOpen == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onOpen))
      .heightIn(min = if (header) 36.dp else MENU_WIDTH),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    lead?.invoke()
    val size = if (header) 12.8.sp else 16.sp
    if (widths == null) {
      cells.forEachIndexed { i, cell ->
        Text(cell, Modifier.weight(columns[i].weight).then(cellPadding), size, maxLines = 1)
      }
    } else {
      Cells(widths, Modifier.weight(1f)) {
        for (cell in cells) Text(cell, cellPadding, size, maxLines = 1)
        if (labels != null) Labels(labels)
      }
    }
    if (menu.isEmpty()) {
      Box(Modifier.width(MENU_WIDTH))
    } else {
      Menu(menu) { open ->
        Box(
          Modifier.size(MENU_WIDTH)
            .describedAs(R.string.common_actionsFor, "name" to cells.first())
            .clickable(role = Role.Button, onClick = open),
          Alignment.Center,
        ) {
          Icon(Icons.more, Modifier.size(16.dp))
        }
      }
    }
  }
}

private val cellPadding = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)

@Composable
private fun Cells(widths: TableWidths, modifier: Modifier, content: @Composable () -> Unit) =
  Layout(content, modifier.horizontalScroll(widths.scroll)) { measurables, constraints ->
    measurables.forEachIndexed { i, cell -> widths.need(i, cell.maxIntrinsicWidth(Constraints.Infinity)) }
    val columns = widths.fill(constraints.minWidth)
    val cells = measurables.mapIndexed { i, cell -> cell.measure(Constraints(maxWidth = columns[i])) }
    val height = maxOf(constraints.minHeight, cells.maxOfOrNull { it.height } ?: 0)
    layout(maxOf(constraints.minWidth, columns.sum()), height) {
      var x = 0
      cells.forEachIndexed { i, cell ->
        cell.placeRelative(x, (height - cell.height) / 2)
        x += columns[i]
      }
    }
  }

@Composable
private fun Labels(labels: List<String>) =
  Row(Modifier.padding(horizontal = 7.dp), Arrangement.spacedBy(6.4.dp)) {
    for (label in labels) {
      Text(label, Modifier.background(Colors.label, small).padding(horizontal = 6.4.dp, vertical = 3.2.dp), maxLines = 1)
    }
  }

/** A time in the numbers of the user's language, to the second. */
@Composable
internal fun formatTime(seconds: Long): String {
  val skeleton = if (DateFormat.is24HourFormat(LocalContext.current)) "yMdHms" else "yMdhms"
  val locale = LocalConfiguration.current.locales[0]
  return SimpleDateFormat(DateFormat.getBestDateTimePattern(locale, skeleton), locale).format(Date(seconds * 1000))
}

/** Copies [text], a secret, and says in [message] what was copied, which the system's own notice doesn't. */
internal fun copySecret(context: Context, toasts: Toasts, text: String, @StringRes message: Int) {
  val clip = ClipData.newPlainText("strims", text)
  // ClipDescription.EXTRA_IS_SENSITIVE, by the name older systems know.
  clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
  context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
  toasts.show(null, Phrase(message), Notification.Status.STATUS_SUCCESS)
}
