// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.RoomListing
import gg.strims.app.chat.Topic
import gg.strims.app.ui.Colors
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr

/** Which of the chat's panels lie over it. */
data class ChatPanels(
  val rooms: Boolean = false,
  val emotes: Boolean = false,
  val tab: MenuTab = MenuTab.Rooms,
)

/** Chat's place in the drawer: the open threads, the active one, and the menu to open more. */
@Composable
fun ChatPane(
  state: ChatState,
  rooms: List<RoomListing>,
  actions: ChatActions,
  drawer: DrawerState,
  modifier: Modifier = Modifier,
  initialPanels: ChatPanels = ChatPanels(),
) {
  var panels by remember { mutableStateOf(initialPanels) }
  val drafts = remember { mutableStateMapOf<Topic, TextFieldValue>() }
  val thread = state.activeThread
  BoxWithConstraints(modifier.fillMaxSize().background(Colors.layoutChat).imePadding().clipToBounds()) {
    val height = maxHeight
    val width = maxWidth
    Column(Modifier.fillMaxSize()) {
      Row(Modifier.fillMaxWidth().height(51.dp), verticalAlignment = Alignment.CenterVertically) {
        val menu =
          @Composable {
            IconButton(Icons.menu, tr(R.string.chat_rooms_menu)) { panels = ChatPanels(rooms = true) }
          }
        val mirrored = LocalChatOnLeft.current
        if (mirrored) menu() else DrawerToggle(drawer)
        RoomCarousel(state, actions, Modifier.weight(1f))
        if (mirrored) DrawerToggle(drawer) else menu()
      }
      Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.chatHeaderBorder))
      if (thread != null) {
        key(thread.topic) {
          Thread(
            state,
            thread,
            actions,
            drawer,
            drafts[thread.topic] ?: TextFieldValue(),
            onDraft = { drafts[thread.topic] = it },
            emotesOpen = panels.emotes,
            onEmotes = { panels = ChatPanels(emotes = it) },
            Modifier.weight(1f),
            menuWidth = minOf(width - 20.dp, 380.dp),
            menuHeight = minOf(height - 10.dp, 500.dp),
          )
        }
      }
    }
    // With no thread the menu is all the chat has.
    RoomMenu(
      open = panels.rooms || thread == null,
      locked = thread == null,
      state,
      rooms,
      actions,
      drawer,
      initialPanels.tab,
      onClose = { panels = ChatPanels() },
    )
  }
}

@Composable
internal fun DrawerToggle(drawer: DrawerState) =
  IconButton(
    if (drawer.open != LocalChatOnLeft.current) Icons.drawerClose else Icons.drawerOpen,
    if (drawer.open) tr(R.string.chat_closeDrawer) else tr(R.string.chat_openDrawer),
  ) {
    drawer.open = !drawer.open
  }

@Composable
internal fun IconButton(
  icon: ImageVector,
  label: String,
  size: Dp = 18.dp,
  onClick: () -> Unit,
) =
  Box(
    Modifier.padding(horizontal = 1.dp)
      .size(48.dp, 51.dp)
      .semantics { contentDescription = label }
      .clickable(role = Role.Button, onClick = onClick),
    Alignment.Center,
  ) {
    Icon(icon, Modifier.size(size))
  }

@Composable
private fun Thread(
  state: ChatState,
  thread: ChatThread,
  actions: ChatActions,
  drawer: DrawerState,
  draft: TextFieldValue,
  onDraft: (TextFieldValue) -> Unit,
  emotesOpen: Boolean,
  onEmotes: (Boolean) -> Unit,
  modifier: Modifier,
  menuWidth: Dp,
  menuHeight: Dp,
) {
  var menuUser by remember { mutableStateOf<ChatUser?>(null) }
  val keyboard = LocalSoftwareKeyboardController.current
  val topic = thread.topic
  val messageActions =
    remember(topic, state.self, actions) {
      MessageActions(
        onSelect = { actions.toggleSelected(topic, it) },
        onUserMenu = { if (it.peerKey != state.self) menuUser = it },
        onRepeat = { actions.send(topic, it) },
      )
    }
  BackHandler(emotesOpen && drawer.open) { onEmotes(false) }
  Box(modifier.fillMaxWidth()) {
    Column(Modifier.fillMaxSize()) {
      Messages(
        thread,
        state.config,
        state.self,
        messageActions,
        onReading = { actions.setReading(topic, it) },
        onClearSelected = { actions.clearSelected(topic) },
        Modifier.weight(1f).fillMaxWidth(),
      )
      if (thread.notice != null) Notice(thread.notice) { actions.dismissNotice(topic) }
      Composer(
        thread,
        state.config,
        draft,
        onDraft,
        onSend = { actions.send(topic, it) },
        onEmotes = {
          if (!emotesOpen) keyboard?.hide()
          onEmotes(!emotesOpen)
        },
      )
    }
    if (emotesOpen) {
      EmoteMenu(
        thread.assets,
        state.config,
        onSelect = { onDraft(draft.insertWord(it)) },
        onClose = { onEmotes(false) },
        Modifier.align(Alignment.BottomEnd)
          .padding(end = 10.dp, bottom = COMPOSER_HEIGHT + 4.dp)
          .width(menuWidth)
          .height(menuHeight - COMPOSER_HEIGHT - 52.dp),
      )
    }
  }
  menuUser?.let { user ->
    UserMenu(user, thread, state.config, actions) { menuUser = null }
  }
}

/** The text with [word] in place of the selection, apart from the words beside it. */
private fun TextFieldValue.insertWord(word: String): TextFieldValue {
  val before = text.substring(0, selection.min)
  val insert = (if (before.isEmpty() || before.last().isWhitespace()) "" else " ") + word + " "
  return TextFieldValue(
    before + insert + text.substring(selection.max),
    TextRange(before.length + insert.length),
  )
}

@Composable
private fun Notice(message: Phrase, onDismiss: () -> Unit) =
  Row(
    Modifier.padding(start = 5.dp, top = 5.dp, end = 10.dp)
      .fillMaxWidth()
      .clip(RoundedCornerShape(3.dp))
      .background(Colors.errorBorder)
      .clickable(onClickLabel = tr(R.string.chat_dismiss), onClick = onDismiss)
      .padding(horizontal = 10.dp, vertical = 6.dp),
    Arrangement.SpaceBetween,
    Alignment.CenterVertically,
  ) {
    Text(tr(message), Modifier.weight(1f), size = 12.8.sp)
    Icon(Icons.close, Modifier.size(16.dp))
  }
