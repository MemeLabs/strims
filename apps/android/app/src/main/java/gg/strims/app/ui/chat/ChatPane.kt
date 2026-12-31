// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.chat.ChatActions
import gg.strims.app.chat.ChatState
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.RoomListing
import gg.strims.app.chat.Topic
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.Colors
import gg.strims.app.ui.DrawerState
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.Text
import gg.strims.app.ui.tr
import gg.strims.network.v1.directory.FrontendGetListingResponse
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.ppspp.proto.Message.DirectoryRef

internal val CHAT_HEADER_HEIGHT = 52.dp

/** How much wider than tall a layout is, at least, when a phone on its side has its keyboard up. */
internal const val SHORT_RATIO = 3f

/** Which of the chat's panels lie over it. */
data class ChatPanels(
  val rooms: Boolean = false,
  val emotes: Boolean = false,
  val tab: MenuTab = MenuTab.Rooms,
)

/** Touches beside the chat, as on the video, which close its panels. */
class OutsideTouches {
  internal var onTouch: () -> Unit = {}
}

val LocalOutsideTouches = staticCompositionLocalOf { OutsideTouches() }

/** Reports this node's touches, which it still gets, to the chat. */
fun Modifier.outsideChat(touches: OutsideTouches): Modifier =
  pointerInput(touches) {
    awaitEachGesture {
      awaitFirstDown(requireUnconsumed = false, PointerEventPass.Initial)
      touches.onTouch()
    }
  }

/** The room the layout has between the system's bars, over the keyboard. */
@Composable
private fun layoutSize(): DpSize {
  val density = LocalDensity.current
  val insets = WindowInsets.systemBars.union(WindowInsets.displayCutout).union(WindowInsets.ime)
  val window = LocalWindowInfo.current.containerSize
  return with(density) {
    DpSize(
      (window.width - insets.getLeft(this, LayoutDirection.Ltr) - insets.getRight(this, LayoutDirection.Ltr)).toDp(),
      (window.height - insets.getTop(this) - insets.getBottom(this)).coerceAtLeast(1).toDp(),
    )
  }
}

/** Chat's place in the drawer: the open threads, the active one, and the menu to open more. */
@Composable
fun ChatPane(
  state: ChatState,
  rooms: List<RoomListing>,
  actions: ChatActions,
  drawer: DrawerState,
  modifier: Modifier = Modifier,
  initialPanels: ChatPanels = ChatPanels(),
  onOpen: (DirectoryItem) -> Unit = {},
) {
  var panels by remember { mutableStateOf(initialPanels) }
  val drafts = remember { mutableStateMapOf<Topic, TextFieldValue>() }
  val emotes = remember { EmoteMenuState() }
  val pictures = rememberEmotes()
  LaunchedEffect(pictures, drawer) { snapshotFlow { drawer.covered }.collect { pictures.covered = it } }
  val carousel = remember { CarouselPlace() }
  val keyboard = LocalSoftwareKeyboardController.current
  val thread = state.activeThread
  val layout = layoutSize()
  val outside = LocalOutsideTouches.current
  SideEffect { outside.onTouch = { panels = ChatPanels() } }
  LaunchedEffect(drawer.open) { if (!drawer.open) panels = ChatPanels() }

  val emoteRoom = thread?.let { rememberEmoteRoom(pictures, it.topic, it.assets) }
  SideEffect { pictures.keep(state.topics) }
  CompositionLocalProvider(LocalEmoteRoom provides emoteRoom) {
    // The emote menu may be larger than the chat, and lies over what is beside it.
    BoxWithConstraints(modifier.zIndex(1f).fillMaxSize().background(Colors.layoutChat).imePadding()) {
      val chat = DpSize(maxWidth, maxHeight)
      val closeEmotes = Modifier.afterTouch({ panels.emotes }) { panels = panels.copy(emotes = false) }
      Box(Modifier.fillMaxSize().then(closeEmotes)) {
        Column(Modifier.fillMaxSize()) {
          if (!drawer.open || layout.width / layout.height < SHORT_RATIO) {
            Header(state, actions, carousel, drawer) { panels = panels.copy(rooms = true) }
          }
          if (thread != null) {
            key(thread.topic) {
              Thread(
                state,
                thread,
                actions,
                drafts[thread.topic] ?: TextFieldValue(),
                onDraft = { drafts[thread.topic] = it },
                onEmotes = {
                  if (!panels.emotes) keyboard?.hide()
                  panels = panels.copy(emotes = !panels.emotes)
                },
                onOpen = { ref, found -> onOpen(ref.item(found, rooms)) },
                Modifier.weight(1f),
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
          onClose = { panels = panels.copy(rooms = false) },
        )
      }
      if (panels.emotes && thread != null) {
        BackHandler(drawer.open) { panels = panels.copy(emotes = false) }
        val place = placeEmoteMenu(layout, chat)
        // Not the thread, which every message changes: the menu would compose anew with each.
        val topic = thread.topic
        val left = LocalChatOnLeft.current && layout.width / layout.height >= 2
        EmoteMenu(
          emotes,
          thread.assets,
          state.config,
          onSelect = { drafts[topic] = (drafts[topic] ?: TextFieldValue()).insertWord(it) },
          onSkinTone = { tone -> actions.configure { it.copy(emoji_skin_tone = tone) } },
          onClose = { panels = panels.copy(emotes = false) },
          Modifier.matchParentSize()
            .wrapContentSize(if (left) Alignment.BottomStart else Alignment.BottomEnd, unbounded = true)
            .padding(start = 10.dp, end = 10.dp, bottom = place.bottom)
            .size(place.width, place.height),
        )
      }
    }
  }
}

/** Calls [then] once a touch that began while [on] is over, and what it touched has answered. */
private fun Modifier.afterTouch(on: () -> Boolean, then: () -> Unit) =
  pointerInput(Unit) {
    awaitEachGesture {
      awaitFirstDown(requireUnconsumed = false, PointerEventPass.Initial)
      if (!on()) return@awaitEachGesture
      do {
        val event = awaitPointerEvent(PointerEventPass.Final)
      } while (event.changes.any { it.pressed })
      then()
    }
  }

/** The stream as the directory lists it, in its network as [rooms] name it. */
private fun DirectoryRef.item(found: FrontendGetListingResponse, rooms: List<RoomListing>): DirectoryItem {
  val network = rooms.find { it.networkKey == network_key }
  return DirectoryItem(
    Network(network?.networkId ?: 0, network?.networkName.orEmpty(), network_key),
    NetworkListingsItem(id = found.id, listing = listing, snippet = found.snippet, user_count = found.user_count),
  )
}

@Composable
private fun Header(
  state: ChatState,
  actions: ChatActions,
  carousel: CarouselPlace,
  drawer: DrawerState,
  onMenu: () -> Unit,
) {
  Row(Modifier.fillMaxWidth().height(CHAT_HEADER_HEIGHT - 1.dp), verticalAlignment = Alignment.CenterVertically) {
    val menu = @Composable { IconButton(Icons.menu, tr(R.string.chat_rooms_menu), onClick = onMenu) }
    val mirrored = LocalChatOnLeft.current
    if (mirrored) menu() else DrawerToggle(drawer)
    RoomCarousel(state, actions, carousel, Modifier.weight(1f))
    if (mirrored) DrawerToggle(drawer) else menu()
  }
  Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.chatHeaderBorder))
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
  draft: TextFieldValue,
  onDraft: (TextFieldValue) -> Unit,
  onEmotes: () -> Unit,
  onOpen: (DirectoryRef, FrontendGetListingResponse) -> Unit,
  modifier: Modifier,
) {
  var menuUser by remember { mutableStateOf<ChatUser?>(null) }
  val touch = remember { LastTouch() }
  val topic = thread.topic
  val messageActions =
    remember(topic, state.self, actions) {
      MessageActions(
        onSelect = { actions.toggleSelected(topic, it) },
        onUserMenu = { if (it.peerKey != state.self) menuUser = it },
        onRepeat = { actions.send(topic, it) },
      )
    }
  Box(modifier.fillMaxWidth().record(touch)) {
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
      Composer(thread, state.config, draft, onDraft, onSend = { actions.send(topic, it) }, onEmotes)
    }
    menuUser?.let { user -> UserMenu(user, thread, state.config, actions, touch, onOpen) { menuUser = null } }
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
