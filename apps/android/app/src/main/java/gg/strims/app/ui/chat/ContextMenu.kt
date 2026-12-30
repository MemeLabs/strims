// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Text

/** Where a node was last touched, for a menu composed in it to open at. */
internal class LastTouch {
  var at: Offset? = null
}

internal fun Modifier.record(touch: LastTouch) =
  pointerInput(touch) {
    awaitEachGesture {
      touch.at = awaitFirstDown(requireUnconsumed = false, PointerEventPass.Initial).position
    }
  }

/** Places a popup's corner [at] a point of its anchor, on the side of it the window has room for. */
internal class AtPoint(private val at: Offset?) : PopupPositionProvider {
  override fun calculatePosition(
    anchorBounds: IntRect,
    windowSize: IntSize,
    layoutDirection: LayoutDirection,
    popupContentSize: IntSize,
  ): IntOffset {
    val point = at?.let { anchorBounds.topLeft + IntOffset(it.x.toInt(), it.y.toInt()) } ?: anchorBounds.center
    return IntOffset(
      fit(point.x, popupContentSize.width, windowSize.width),
      fit(point.y, popupContentSize.height, windowSize.height),
    )
  }

  private fun fit(at: Int, size: Int, window: Int) =
    (if (at + size > window) at - size else at).coerceIn(0, (window - size).coerceAtLeast(0))
}

/** A menu over the window, open where its parent was last touched. */
@Composable
internal fun ContextMenu(touch: LastTouch, onClose: () -> Unit, content: @Composable () -> Unit) =
  Popup(remember { AtPoint(touch.at) }, onClose, PopupProperties(focusable = true)) {
    Column(
      Modifier.width(IntrinsicSize.Max)
        .widthIn(max = 312.dp)
        .background(Colors.contextMenu, RoundedCornerShape(3.2.dp))
        .verticalScroll(rememberScrollState())
        .padding(vertical = 3.2.dp)
    ) {
      content()
    }
  }

@Composable
internal fun MenuItem(label: String, enabled: Boolean = true, onClick: () -> Unit) =
  Text(
    label,
    Modifier.fillMaxWidth()
      .clickable(enabled, role = Role.Button, onClick = onClick)
      .padding(horizontal = 12.8.dp, vertical = 11.dp),
    color = if (enabled) Colors.contextMenuItem else Colors.contextMenuDisabled,
  )
