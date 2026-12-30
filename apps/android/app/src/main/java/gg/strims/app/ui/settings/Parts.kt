// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import android.widget.Toast
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.R
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.InputError
import gg.strims.app.ui.Text
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.tr
import java.text.DateFormat
import java.util.Date

/** Whether labels have a column beside their fields, and tables their lesser columns. */
internal val LocalWide = compositionLocalOf { false }

private val rounded = RoundedCornerShape(5.dp)
private val small = RoundedCornerShape(4.dp)
private val MENU_WIDTH = 48.dp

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
    Modifier.fillMaxWidth().padding(bottom = 5.dp).heightIn(min = 40.dp),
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
    Modifier.widthIn(max = 1000.dp)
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
internal fun Button(label: String, enabled: Boolean = true, onClick: () -> Unit) =
  Text(
    label,
    Modifier.padding(vertical = 4.dp)
      .clip(small)
      .background(if (enabled) Colors.input else Colors.inputDisabled)
      .clickable(enabled, role = Role.Button, onClick = onClick)
      .padding(horizontal = 12.8.dp, vertical = 8.dp),
    color = if (enabled) Colors.inputText else Colors.inputTextDisabled,
  )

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

/** A table's column, and its share of the width. */
internal class TableColumn(@param:StringRes val title: Int, val weight: Float = 1f)

/** A page that is one table, or [onEmpty] when it has no rows. */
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
  cells: @Composable (T) -> List<String>,
) {
  val all = rows.value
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
) {
  val top = if (header) 4.dp else 0.dp
  val bottom = if (last) 4.dp else 0.dp
  val shape = RoundedCornerShape(top, top, bottom, bottom)
  Row(
    Modifier.widthIn(max = 1000.dp)
      .fillMaxWidth()
      .clip(shape)
      .background(if (header) Colors.tableHeader else Colors.table)
      .border(0.5.dp, Colors.tableBorder, shape)
      .then(if (onOpen == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onOpen))
      .heightIn(min = if (header) 36.dp else MENU_WIDTH),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    lead?.invoke()
    cells.forEachIndexed { i, cell ->
      Text(
        cell,
        Modifier.weight(columns[i].weight).padding(horizontal = 10.dp, vertical = 8.dp),
        if (header) 12.8.sp else 16.sp,
        maxLines = 1,
      )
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

internal fun formatTime(seconds: Long): String =
  DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(seconds * 1000))

/** Copies [text], a secret, and says so where the system doesn't. */
internal fun copySecret(context: Context, text: String, @StringRes message: Int) {
  val clip = ClipData.newPlainText("strims", text)
  // ClipDescription.EXTRA_IS_SENSITIVE, by the name older systems know.
  clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
  context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
  if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
}
