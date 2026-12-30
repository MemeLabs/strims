// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import androidx.annotation.StringRes
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcException
import gg.strims.chat.v1.errors.ErrorCode
import gg.strims.network.v1.directory.FrontendGetListingRequest
import gg.strims.network.v1.directory.FrontendGetListingResponse
import gg.strims.network.v1.directory.FrontendJoinRequest
import gg.strims.network.v1.directory.FrontendPartRequest
import gg.strims.network.v1.directory.FrontendWatchListingUsersRequest
import gg.strims.network.v1.directory.FrontendWatchListingUsersResponse.UserEventType
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingQuery
import gg.strims.ppspp.proto.ClientMuteRequest
import gg.strims.ppspp.proto.ClientSendMessageRequest
import gg.strims.ppspp.proto.ClientUnmuteRequest
import gg.strims.ppspp.proto.DeleteWhisperThreadRequest
import gg.strims.ppspp.proto.HighlightRequest
import gg.strims.ppspp.proto.IgnoreRequest
import gg.strims.ppspp.proto.ListWhispersRequest
import gg.strims.ppspp.proto.MarkWhispersReadRequest
import gg.strims.ppspp.proto.Message.DirectoryRef
import gg.strims.ppspp.proto.OpenClientRequest
import gg.strims.ppspp.proto.OpenClientResponse
import gg.strims.ppspp.proto.SetUIConfigRequest
import gg.strims.ppspp.proto.TagRequest
import gg.strims.ppspp.proto.UIConfig
import gg.strims.ppspp.proto.UnhighlightRequest
import gg.strims.ppspp.proto.UnignoreRequest
import gg.strims.ppspp.proto.UntagRequest
import gg.strims.ppspp.proto.WatchUIConfigResponse
import gg.strims.ppspp.proto.WatchWhispersResponse
import gg.strims.ppspp.proto.WhisperRecord
import gg.strims.ppspp.proto.WhisperRequest
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import okio.ByteString

/** What the chat's views ask for. */
interface ChatActions {
  fun openRoom(room: RoomListing) {}

  fun openWhispers(peer: ByteString, networkKey: ByteString, alias: String) {}

  fun deleteWhispers(peer: ByteString) {}

  fun refreshChatters() {}

  /** Changes the chat's settings, which show at once and are the node's to keep. */
  fun configure(f: (UIConfig) -> UIConfig) {}

  fun activate(topic: Topic) {}

  fun close(topic: Topic) {}

  fun markRead(topic: Topic) {}

  fun send(topic: Topic, body: String) {}

  fun dismissNotice(topic: Topic) {}

  fun toggleSelected(topic: Topic, peers: List<ByteString>) {}

  fun clearSelected(topic: Topic) {}

  fun setReading(topic: Topic, reading: Boolean) {}

  fun setHighlighted(topic: Topic, alias: String, peer: ByteString, on: Boolean) {}

  fun setIgnored(topic: Topic, alias: String, peer: ByteString, on: Boolean) {}

  /** Tags a peer with a color's name, or takes their tag off. */
  fun setTag(topic: Topic, alias: String, peer: ByteString, color: String?) {}

  /** What the directory has of a stream someone watches, or null if it doesn't say. */
  suspend fun getListing(ref: DirectoryRef): FrontendGetListingResponse? = null
}

/** The profile's chat: its open rooms and whispers, over the node's frontend. */
class ChatController(private val scope: CoroutineScope) : ChatActions {
  private val mutableState = MutableStateFlow(ChatState())
  val state: StateFlow<ChatState> = mutableState

  private var frontend: Frontend? = null
  private val jobs = HashMap<Topic, Job>()
  private val records = HashMap<Topic, Map<Long, WhisperRecord>>()
  private var savedConfig: UIConfig? = null
  private val saving = Mutex()
  private val unsaved = AtomicInteger()

  /** Told what went wrong where no open thread can say so. */
  var onFailure: (Phrase) -> Unit = {}

  private var foreground = true
  private var shown = false

  private val visible: Boolean
    get() = foreground && shown

  private fun ChatState.sees(topic: Topic) = visible && active == topic

  /** Follows [profile]'s settings and whispers, until cancelled. */
  suspend fun run(frontend: Frontend, profile: ByteString?) {
    this.frontend = frontend
    mutableState.value = ChatState(self = profile)
    try {
      coroutineScope {
        launch { frontend.chat.watchUIConfig().collect(::onConfig) }
        launch { frontend.chat.watchWhispers().collect(::onWhisper) }
      }
      awaitCancellation()
    } finally {
      jobs.values.forEach { it.cancel() }
      jobs.clear()
      records.clear()
      savedConfig = null
      this.frontend = null
      mutableState.value = ChatState()
    }
  }

  fun setForeground(value: Boolean) {
    foreground = value
    markActiveRead()
  }

  /** Whether the drawer that holds the chat is open. */
  fun setShown(value: Boolean) {
    shown = value
    markActiveRead()
  }

  private fun markActiveRead() {
    if (visible) state.value.active?.let(::markRead)
  }

  override fun openRoom(room: RoomListing) {
    val frontend = frontend ?: return
    val topic = Topic(Topic.Type.Room, room.serverKey)
    mutableState.update { it.open(ChatThread(topic, room.networkKey, room.name)) }
    if (jobs[topic]?.isActive != true) {
      // It sends its recent messages again.
      edit(topic) { it.copy(messages = emptyList(), users = emptyMap(), notice = null) }
      jobs[topic] = scope.launch { followRoom(frontend, topic, room) }
    }
    markActiveRead()
  }

  private suspend fun followRoom(frontend: Frontend, topic: Topic, room: RoomListing) = coroutineScope {
    val query = ListingQuery(listing = Listing(chat = Listing.Chat(key = room.serverKey)))
    val others =
      listOf(
        launch { quietly { join(frontend, room.networkKey, query) } },
        launch { quietly { followUsers(frontend, topic, room.networkKey, query) } },
      )
    val error =
      try {
        frontend.chat.openClient(OpenClientRequest(room.networkKey, room.serverKey)).collect {
          onRoom(topic, it)
        }
        null
      } catch (e: IOException) {
        e.phrase(R.string.chat_roomClosed)
      }
    others.forEach { it.cancel() }
    edit(topic) { it.copy(open = false, notice = error ?: Phrase(R.string.chat_roomClosed)) }
  }

  private fun onRoom(topic: Topic, res: OpenClientResponse) {
    val bundle = res.asset_bundle
    mutableState.update { s ->
      s.edit(topic) { t ->
        when {
          res.open_ != null -> t.copy(open = true)
          bundle != null ->
            t.copy(
              assets = t.assets + bundle,
              label = bundle.room?.name?.ifEmpty { null } ?: t.label,
              icon = bundle.icon ?: t.icon,
            )
          else ->
            res.server_events?.events.orEmpty().mapNotNull { it.message }.fold(t) { thread, message ->
              thread.add(message, s.sees(topic), s.config.ui.max_lines.coerceAtLeast(1))
            }
        }
      }
    }
  }

  private suspend fun join(frontend: Frontend, networkKey: ByteString, query: ListingQuery) {
    var id: Long? = null
    try {
      // Cancelled halfway, it could join with no way to leave.
      withContext(NonCancellable) { id = frontend.directory.join(FrontendJoinRequest(networkKey, query)).id }
      awaitCancellation()
    } finally {
      withContext(NonCancellable) {
        id?.let { quietly { frontend.directory.part(FrontendPartRequest(networkKey, it)) } }
      }
    }
  }

  private suspend fun followUsers(
    frontend: Frontend,
    topic: Topic,
    networkKey: ByteString,
    query: ListingQuery,
  ) =
    frontend.directory.watchListingUsers(FrontendWatchListingUsersRequest(networkKey, query)).collect { res ->
      edit(topic) { t ->
        val ids = res.users.map { it.id }.toSet()
        t.copy(
          users =
            if (res.type == UserEventType.USER_EVENT_TYPE_PART) t.users - ids
            else t.users + res.users.associate { it.id to it.Alias }
        )
      }
    }

  override fun openWhispers(peer: ByteString, networkKey: ByteString, alias: String) {
    val frontend = frontend ?: return
    val topic = Topic(Topic.Type.Whisper, peer)
    val known = topic in state.value.threads
    mutableState.update { it.open(ChatThread(topic, networkKey, alias, open = true)) }
    markActiveRead()
    if (known) return
    jobs[topic] = scope.launch {
      val res =
        try {
          frontend.chat.listWhispers(ListWhispersRequest(peer))
        } catch (e: IOException) {
          // There is no thread until the first whisper.
          if (e is RpcException && e.code == ErrorCode.NOT_FOUND.value) return@launch
          return@launch edit(topic) { it.copy(notice = e.phrase(R.string.chat_refused)) }
        } catch (_: TimeoutCancellationException) {
          return@launch edit(topic) { it.copy(notice = Phrase(R.string.chat_noAnswer)) }
        }
      // The watch may have brought newer records meanwhile.
      val all = res.whispers.associateBy { it.id } + records[topic].orEmpty()
      records[topic] = all
      edit(topic) { t ->
        t.withWhispers(all.values).copy(label = res.thread?.alias?.ifEmpty { null } ?: t.label)
      }
    }
  }

  private fun onWhisper(res: WatchWhispersResponse) {
    val topic = Topic(Topic.Type.Whisper, res.peer_key)
    val thread = res.thread_update
    val record = res.whisper_update
    val deleted = res.whisper_delete
    when {
      thread != null ->
        mutableState.update { s ->
          val unread = if (s.sees(topic)) 0 else thread.unread_count
          s.copy(whispers = s.whispers + (res.peer_key to thread.copy(unread_count = unread)))
            .edit(topic) { it.copy(label = thread.alias, unread = unread) }
        }
      res.thread_delete != null -> {
        mutableState.update { it.copy(whispers = it.whispers - res.peer_key) }
        close(topic)
      }
      topic !in state.value.threads -> {}
      record != null -> {
        editRecords(topic) { it + (record.id to record) }
        if (state.value.sees(topic)) markRead(topic)
      }
      deleted != null -> editRecords(topic) { it - deleted.record_id }
    }
  }

  private fun editRecords(topic: Topic, f: (Map<Long, WhisperRecord>) -> Map<Long, WhisperRecord>) {
    val next = f(records[topic].orEmpty())
    records[topic] = next
    edit(topic) { it.withWhispers(next.values) }
  }

  override fun deleteWhispers(peer: ByteString) =
    call(state.value.active, R.string.chat_whispers_deleteError to state.value.whispers[peer]?.alias.orEmpty()) {
      it.chat.deleteWhisperThread(DeleteWhisperThreadRequest(peer))
    }

  override fun refreshChatters() = ask { frontend ->
    val res = frontend.directory.getUsers()
    val self = state.value.self
    val chatters =
      res.users
        .filter { it.peer_key != self }
        .mapNotNull { user ->
          val alias = user.aliases.firstOrNull() ?: return@mapNotNull null
          val network = alias.network_ids.firstNotNullOfOrNull { res.networks[it] }
          Chatter(user.peer_key, alias.alias, network?.key ?: return@mapNotNull null)
        }
        .sortedBy { it.alias.lowercase() }
    mutableState.update { it.copy(chatters = chatters) }
  }

  override fun activate(topic: Topic) {
    mutableState.update { if (topic in it.threads) it.copy(active = topic) else it }
    markActiveRead()
  }

  override fun close(topic: Topic) {
    jobs.remove(topic)?.cancel()
    records.remove(topic)
    mutableState.update { it.close(topic) }
    markActiveRead()
  }

  override fun markRead(topic: Topic) {
    val s = state.value
    if (topic.type == Topic.Type.Whisper && topic in s.threads) {
      ask { it.chat.markWhispersRead(MarkWhispersReadRequest(topic.key)) }
      mutableState.update {
        val thread = it.whispers[topic.key] ?: return@update it
        it.copy(whispers = it.whispers + (topic.key to thread.copy(unread_count = 0)))
      }
    }
    edit(topic) { it.copy(unread = 0) }
  }

  override fun send(topic: Topic, body: String) {
    val thread = state.value.threads[topic] ?: return
    dismissNotice(topic)
    if (topic.type == Topic.Type.Whisper) {
      val req = WhisperRequest(network_key = thread.networkKey, peer_key = topic.key, body = body)
      return call(topic) { it.chat.whisper(req) }
    }
    val command = parseCommand(body) ?: return say(thread, body)
    val network = thread.networkKey
    val (alias, second) = command.args(2)
    when (command.name) {
      "me" -> say(thread, "/me ${command.args(1)[0]}")
      "spoiler" -> say(thread, "|| ${command.args(1)[0]} ||")
      "whisper" ->
        call(topic) { it.chat.whisper(WhisperRequest(network_key = network, alias = alias, body = second)) }
      "ignore" -> call(topic) { it.chat.ignore(IgnoreRequest(network, alias, second)) }
      "unignore" -> call(topic) { it.chat.unignore(UnignoreRequest(network, alias)) }
      "highlight" -> call(topic) { it.chat.highlight(HighlightRequest(network, alias)) }
      "unhighlight" -> call(topic) { it.chat.unhighlight(UnhighlightRequest(network, alias)) }
      "tag" -> call(topic) { it.chat.tag(TagRequest(network, alias, second)) }
      "untag" -> call(topic) { it.chat.untag(UntagRequest(network, alias)) }
      "mute" -> {
        val (_, duration, message) = command.args(3)
        call(topic) { it.chat.clientMute(ClientMuteRequest(network, topic.key, alias, duration, message)) }
      }
      "unmute" -> call(topic) { it.chat.clientUnmute(ClientUnmuteRequest(network, topic.key, alias)) }
      "maxlines" -> {
        val lines = alias.toIntOrNull()?.takeIf { it > 0 }
        if (lines == null) notify(topic, Phrase(R.string.chat_maxLinesUsage))
        else configure(topic) { it.copy(max_lines = lines) }
      }
      "timestampformat" ->
        configure(topic) { it.copy(timestamp_format = command.args(1)[0]) }
      "hideemote" -> configure(topic) { it.copy(hidden_emotes = (it.hidden_emotes + alias).distinct()) }
      "unhideemote" -> configure(topic) { it.copy(hidden_emotes = it.hidden_emotes - alias) }
      "resetconfig" -> configure(topic) { ChatConfig.DEFAULT_UI_CONFIG }
      "exit" -> close(topic)
      else -> notify(topic, Phrase(R.string.chat_unknownCommand, "command" to command.name))
    }
  }

  private fun say(thread: ChatThread, body: String) {
    val req = ClientSendMessageRequest(thread.networkKey, thread.topic.key, body)
    call(thread.topic) { it.chat.clientSendMessage(req) }
  }

  /**
   * Takes what the node has, but for settings changed here since: what it
   * says of them until they are saved is out of date.
   */
  private fun onConfig(res: WatchUIConfigResponse) {
    res.ui_config?.let { savedConfig = it }
    val taken = if (unsaved.get() > 0) res.copy(ui_config = null) else res
    mutableState.update { it.copy(config = it.config + taken) }
  }

  override fun configure(f: (UIConfig) -> UIConfig) = configure(state.value.active, f)

  private fun configure(topic: Topic?, f: (UIConfig) -> UIConfig) {
    if (frontend == null) return
    unsaved.incrementAndGet()
    setConfig(f)
    call(topic) {
      var saved = false
      try {
        saving.withLock { it.chat.setUIConfig(SetUIConfigRequest(state.value.config.ui)) }
        saved = true
      } finally {
        if (unsaved.decrementAndGet() == 0) {
          val last = savedConfig
          setConfig { ui -> if (saved) ui.copy(version = last?.version) else last ?: ui }
        }
      }
    }
  }

  private fun setConfig(f: (UIConfig) -> UIConfig) =
    mutableState.update { it.copy(config = it.config.copy(ui = f(it.config.ui))) }

  override fun dismissNotice(topic: Topic) = edit(topic) { it.copy(notice = null) }

  override fun toggleSelected(topic: Topic, peers: List<ByteString>) =
    edit(topic) { it.toggleSelected(peers) }

  override fun clearSelected(topic: Topic) = edit(topic) { it.copy(selected = emptySet()) }

  override fun setReading(topic: Topic, reading: Boolean) = edit(topic) { it.copy(reading = reading) }

  override fun setHighlighted(topic: Topic, alias: String, peer: ByteString, on: Boolean) =
    moderate(topic, alias, if (on) R.string.chat_user_highlightError else R.string.chat_user_unhighlightError) {
      frontend,
      network ->
      if (on) frontend.chat.highlight(HighlightRequest(network, alias))
      else frontend.chat.unhighlight(UnhighlightRequest(network, peer_key = peer))
    }

  override fun setIgnored(topic: Topic, alias: String, peer: ByteString, on: Boolean) =
    moderate(topic, alias, if (on) R.string.chat_user_ignoreError else R.string.chat_user_unignoreError) {
      frontend,
      network ->
      if (on) frontend.chat.ignore(IgnoreRequest(network, alias))
      else frontend.chat.unignore(UnignoreRequest(network, peer_key = peer))
    }

  override fun setTag(topic: Topic, alias: String, peer: ByteString, color: String?) =
    moderate(topic, alias, if (color != null) R.string.chat_user_tagError else R.string.chat_user_untagError) {
      frontend,
      network ->
      if (color != null) frontend.chat.tag(TagRequest(network, alias, color))
      else frontend.chat.untag(UntagRequest(network, peer_key = peer))
    }

  override suspend fun getListing(ref: DirectoryRef): FrontendGetListingResponse? {
    val req = FrontendGetListingRequest(ListingQuery(id = ref.directory_id), ref.network_key)
    var res: FrontendGetListingResponse? = null
    quietly { res = frontend?.directory?.getListing(req) }
    return res
  }

  private fun moderate(
    topic: Topic,
    alias: String,
    @StringRes failed: Int,
    f: suspend (Frontend, ByteString) -> Unit,
  ) {
    val network = state.value.threads[topic]?.networkKey ?: return
    call(topic, failed to alias) { f(it, network) }
  }

  /** Asks the node for what nobody waits on. */
  private fun ask(f: suspend (Frontend) -> Unit) {
    val frontend = frontend ?: return
    scope.launch { quietly { f(frontend) } }
  }

  /**
   * Calls the node, and says in [topic]'s thread when that fails, or with that closed to [onFailure]; first, if given,
   * the message for what [failed] and the name of whom it was about.
   */
  private fun call(topic: Topic?, failed: Pair<Int, String>? = null, f: suspend (Frontend) -> Unit) {
    val frontend = frontend ?: return
    scope.launch {
      val why =
        try {
          f(frontend)
          return@launch
        } catch (e: IOException) {
          e.phrase(R.string.chat_refused)
        } catch (_: TimeoutCancellationException) {
          Phrase(R.string.chat_noAnswer)
        }
      // The session it was for is over.
      if (frontend !== this@ChatController.frontend) return@launch
      val notice =
        failed?.let { (id, name) ->
          Phrase(R.string.common_errorDetail, "what" to Phrase(id, "name" to name), "why" to why)
        } ?: why
      if (topic != null && topic in state.value.threads) notify(topic, notice) else onFailure(notice)
    }
  }

  private suspend fun quietly(f: suspend () -> Unit) {
    try {
      f()
    } catch (_: IOException) {} catch (_: TimeoutCancellationException) {}
  }

  private fun notify(topic: Topic, notice: Phrase) = edit(topic) { it.copy(notice = notice) }

  private fun edit(topic: Topic, f: (ChatThread) -> ChatThread) = mutableState.update { it.edit(topic, f) }
}
