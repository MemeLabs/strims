// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.isContinuation
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr
import okio.ByteString

/** A thread's messages, newest at the bottom, where the list stays unless scrolled away. */
@Composable
fun Messages(
  thread: ChatThread,
  config: ChatConfig,
  self: ByteString?,
  actions: MessageActions,
  onReading: (Boolean) -> Unit,
  onClearSelected: () -> Unit,
  modifier: Modifier = Modifier,
) {
  val list = rememberLazyListState()
  var following by remember { mutableStateOf(true) }
  val slack = with(LocalDensity.current) { 20.dp.roundToPx() }
  val shown =
    remember(thread.messages, thread.assets, config) {
      thread.messages.filterNot { config.hides(it.message, thread.assets) }
    }
  val continued = remember(shown) { shown.indices.map(shown::isContinuation) }

  LaunchedEffect(list) {
    snapshotFlow {
        val bottom = list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset <= slack
        list.isScrollInProgress to bottom
      }
      .collect { (scrolling, bottom) -> if (scrolling || bottom) following = bottom }
  }
  val currentOnReading by rememberUpdatedState(onReading)
  LaunchedEffect(following) { currentOnReading(!following) }
  DisposableEffect(Unit) { onDispose { currentOnReading(false) } }
  // The list keeps the row it shows first in place, so a new last message
  // would arrive out of view.
  val last = shown.lastOrNull()
  val seen = remember { arrayOf(last) }
  SideEffect {
    if (seen[0] != last && following) list.requestScrollToItem(0)
    seen[0] = last
  }

  Box(modifier.pointerInput(Unit) { detectTapGestures { onClearSelected() } }) {
    EmoteSurface(Modifier.fillMaxSize()) {
      LazyColumn(Modifier.fillMaxSize(), list, reverseLayout = true, verticalArrangement = Arrangement.Top) {
        itemsIndexed(shown.asReversed(), key = { _, item -> item.id }) { i, item ->
          ChatMessageView(
            item,
            continued.getOrElse(shown.lastIndex - i) { false },
            latest = i == 0,
            config,
            self,
            dimmed = !config.focuses(item.message, thread.selected),
            actions,
          )
        }
      }
    }
    if (!following) {
      Row(
        Modifier.align(Alignment.BottomCenter)
          .padding(start = 5.dp, end = 10.dp, bottom = 5.dp)
          .fillMaxWidth()
          .clip(RoundedCornerShape(3.dp))
          .background(Colors.landingForm)
          .clickable(role = Role.Button) {
            following = true
            list.requestScrollToItem(0)
          }
          .padding(horizontal = 10.dp, vertical = 5.dp),
        Arrangement.SpaceBetween,
        Alignment.CenterVertically,
      ) {
        Text(tr(R.string.chat_moreMessagesBelow), size = 12.8.sp, color = Colors.chatResume)
        Icon(Icons.arrowDownCircle, Modifier.size(16.dp), Colors.chatResume)
      }
    }
  }
}
