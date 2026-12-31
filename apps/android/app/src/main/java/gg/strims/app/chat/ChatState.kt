// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.Phrase
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.MessageState
import gg.strims.ppspp.proto.Modifier
import gg.strims.ppspp.proto.Tag
import gg.strims.ppspp.proto.UIConfig
import gg.strims.ppspp.proto.UIConfigTag
import gg.strims.ppspp.proto.WatchUIConfigResponse
import gg.strims.ppspp.proto.WhisperRecord
import gg.strims.ppspp.proto.WhisperThread
import gg.strims.type.Image
import okio.ByteString

/** A room by its server's key, or whispers by the other peer's. */
data class Topic(val type: Type, val key: ByteString) {
  enum class Type { Room, Whisper }
}

/** A room the directory lists. */
data class RoomListing(
  val networkId: Long,
  val networkName: String,
  val networkKey: ByteString,
  val serverKey: ByteString,
  val name: String,
  val userCount: Int,
)

/** Someone on a network, and the key of a network to whisper to them on. */
data class Chatter(val peerKey: ByteString, val alias: String, val networkKey: ByteString)

/** A message as a list shows it: a combo's messages are one entry, with one [id]. */
data class ChatMessage(
  val id: Long,
  val message: Message,
  val state: MessageState = MessageState.MESSAGE_STATE_DELIVERED,
)

/** What a room's server gives its messages: emotes, their modifiers and tags. */
data class RoomAssets(
  private val emotesById: Map<Long, Emote> = emptyMap(),
  private val modifiersById: Map<Long, Modifier> = emptyMap(),
  private val tagsById: Map<Long, Tag> = emptyMap(),
) {
  val emotes: Map<String, Emote> =
    emotesById.values.sortedBy { it.name.lowercase() }.associateBy { it.name }
  val modifiers: List<String> =
    modifiersById.values.filter { !it.internal_ }.map { it.name }.sorted()
  val tags: Map<String, Tag> = tagsById.values.associateBy { it.name }

  /** What makes [old]'s emotes and modifiers these. */
  fun since(old: RoomAssets): AssetBundle {
    // By identity: comparing them would read all their pictures.
    fun <T> changed(now: Map<Long, T>, then: Map<Long, T>) = now.filter { (id, it) -> then[id] !== it }.values.toList()
    // Of two with one name the later counts, and a delta can only add at the end.
    fun reordered(now: Set<Long>, then: Set<Long>) = now.toList() != (then intersect now).toList() + (now - then)
    val removed = (old.emotesById.keys - emotesById.keys) + (old.modifiersById.keys - modifiersById.keys)
    // A removed id goes from both kinds, and the other may have it now.
    if (
      removed.any { it in emotesById || it in modifiersById } ||
        reordered(emotesById.keys, old.emotesById.keys) ||
        reordered(modifiersById.keys, old.modifiersById.keys)
    ) {
      return AssetBundle(emotes = emotesById.values.toList(), modifiers = modifiersById.values.toList())
    }
    return AssetBundle(
      is_delta = true,
      removed_ids = removed.toList(),
      emotes = changed(emotesById, old.emotesById),
      modifiers = changed(modifiersById, old.modifiersById),
    )
  }

  operator fun plus(bundle: AssetBundle): RoomAssets {
    val base = if (bundle.is_delta) this else RoomAssets()
    return RoomAssets(
      base.emotesById - bundle.removed_ids + bundle.emotes.associateBy { it.id },
      base.modifiersById - bundle.removed_ids + bundle.modifiers.associateBy { it.id },
      base.tagsById - bundle.removed_ids + bundle.tags.associateBy { it.id },
    )
  }
}

data class ChatThread(
  val topic: Topic,
  /** The network its messages go by. */
  val networkKey: ByteString,
  val label: String = "",
  val icon: Image? = null,
  val open: Boolean = false,
  val messages: List<ChatMessage> = emptyList(),
  val assets: RoomAssets = RoomAssets(),
  /** The people in the room, by their session's id. */
  val users: Map<Long, String> = emptyMap(),
  val unread: Int = 0,
  /** The peers whose messages stand out; the rest dim while there are any. */
  val selected: Set<ByteString> = emptySet(),
  /** The reader is back in the messages, which are kept until they return. */
  val reading: Boolean = false,
  /** What went wrong last, until dismissed. */
  val notice: Phrase? = null,
  private val nextId: Long = 0,
) {
  /** Adds a room's message: a combo's next takes the place of its last. */
  fun add(message: Message, visible: Boolean, maxLines: Int): ChatThread {
    val combo = message.entities?.emotes?.singleOrNull()?.combo ?: 0
    val last = messages.lastOrNull()
    val next =
      if (combo > 0 && last != null) messages.dropLast(1) + last.copy(message = message)
      else messages + ChatMessage(nextId, message)
    // Trimmed only once they are double, so that not every message moves the rest.
    val trim = !reading && next.size > maxLines * 2
    return copy(
      messages = if (trim) next.takeLast(maxLines) else next,
      nextId = nextId + 1,
      unread = if (visible) 0 else unread + 1,
    )
  }

  /** The thread with these whispers; one opened without a network takes the last whisper's. */
  fun withWhispers(records: Collection<WhisperRecord>): ChatThread =
    copy(
      networkKey =
        if (networkKey.size > 0) networkKey
        else records.maxByOrNull { it.message?.server_time ?: 0 }?.network_key ?: networkKey,
      messages =
        records
          .filter { it.message != null }
          .sortedBy { it.message!!.server_time }
          .map { ChatMessage(it.id, it.message!!, it.state) }
    )

  /** Selects the first of [peers], or if it was selected no longer, and the rest. */
  fun toggleSelected(peers: List<ByteString>): ChatThread {
    val first = peers.firstOrNull() ?: return this
    return copy(selected = (if (first in selected) selected - first else selected + first) + peers.drop(1))
  }
}

/** The stream [peer] watches, as last said with a message by them or one that names them. */
fun ChatThread.watchedBy(peer: ByteString): Message.DirectoryRef? {
  for ((_, message) in messages.asReversed()) {
    if (message.peer_key == peer) return message.viewed_listing
    message.entities?.nicks?.find { it.peer_key == peer }?.let { return it.viewed_listing }
  }
  return null
}

/** The node's chat settings: how messages show, and whose. */
data class ChatConfig(
  val ui: UIConfig = DEFAULT_UI_CONFIG,
  val highlights: Set<ByteString> = emptySet(),
  val tags: Map<ByteString, UIConfigTag> = emptyMap(),
  val ignores: Set<ByteString> = emptySet(),
) {
  operator fun plus(res: WatchUIConfigResponse): ChatConfig =
    copy(
      ui = res.ui_config ?: ui,
      highlights =
        highlights + setOfNotNull(res.ui_config_highlight?.peer_key) -
          setOfNotNull(res.ui_config_highlight_delete?.peer_key),
      tags =
        tags + listOfNotNull(res.ui_config_tag).associateBy { it.peer_key } -
          setOfNotNull(res.ui_config_tag_delete?.peer_key),
      ignores =
        ignores + setOfNotNull(res.ui_config_ignore?.peer_key) -
          setOfNotNull(res.ui_config_ignore_delete?.peer_key),
    )

  /** Whether the message is kept from view. */
  fun hides(message: Message, assets: RoomAssets): Boolean {
    val entities = message.entities
    // A combo is of many people, and names none.
    val combo = entities?.emotes.orEmpty().any { it.combo > 0 }
    return (!combo && message.peer_key in ignores) ||
      (ui.ignore_mentions && entities?.nicks.orEmpty().any { it.peer_key in ignores }) ||
      (ui.hide_nsfw && entities?.tags.orEmpty().any { assets.tags[it.name]?.sensitive == true })
  }

  /** Whether the message is by someone highlighted, or calls for [self]. */
  fun highlights(message: Message, self: ByteString?): Boolean {
    if (message.peer_key == self) return false
    return message.peer_key in highlights ||
      (ui.highlight && message.entities?.nicks.orEmpty().any { it.peer_key == self }) ||
      ui.custom_highlight.any { it in message.body }
  }

  /** Whether the message stays lit while only [selected] people's do. */
  fun focuses(message: Message, selected: Set<ByteString>): Boolean =
    selected.isEmpty() ||
      message.peer_key in selected ||
      (ui.focus_mentioned && message.entities?.nicks.orEmpty().any { it.peer_key in selected })

  companion object {
    /** As the web's, until the node's own arrives. */
    val DEFAULT_UI_CONFIG =
      UIConfig(
        show_flair_icons = true,
        timestamp_format = "HH:mm",
        max_lines = 1024,
        notification_whisper = true,
        notification_highlight = true,
        highlight = true,
        show_whispers_in_chat = true,
        notification_timeout = true,
        autocomplete_helper = true,
        autocomplete_emote_preview = true,
        animate_forever = true,
        formatter_green = true,
        formatter_emote = true,
        formatter_combo = true,
        emote_modifiers = true,
        shorten_links = true,
        normalize_alias_case = true,
        user_presence_indicator = UIConfig.UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR,
        replicate = true,
      )
  }
}

data class ChatState(
  val self: ByteString? = null,
  val config: ChatConfig = ChatConfig(),
  val threads: Map<Topic, ChatThread> = emptyMap(),
  /** The open threads, in the order opened. */
  val topics: List<Topic> = emptyList(),
  val active: Topic? = null,
  /** The whisper threads the node keeps, open or not. */
  val whispers: Map<ByteString, WhisperThread> = emptyMap(),
  val chatters: List<Chatter> = emptyList(),
) {
  val activeThread: ChatThread?
    get() = threads[active]

  fun open(thread: ChatThread): ChatState =
    if (thread.topic in threads) copy(active = thread.topic)
    else
      copy(
        threads = threads + (thread.topic to thread),
        topics = topics + thread.topic,
        active = thread.topic,
      )

  /** Closes a thread; the next one along, else the one before, becomes active. */
  fun close(topic: Topic): ChatState {
    val i = topics.indexOf(topic)
    val next = if (active == topic) topics.getOrNull(i + 1) ?: topics.getOrNull(i - 1) else active
    return copy(threads = threads - topic, topics = topics - topic, active = next)
  }

  fun edit(topic: Topic?, f: (ChatThread) -> ChatThread): ChatState {
    val thread = threads[topic] ?: return this
    return copy(threads = threads + (thread.topic to f(thread)))
  }
}

/**
 * Whether the message at [i] goes without its author: the one before it is
 * by the same peer, neither is a `/me`, and it isn't a combo.
 */
fun List<ChatMessage>.isContinuation(i: Int): Boolean {
  val message = this[i].message
  val prev = getOrNull(i - 1)?.message ?: return false
  return prev.peer_key == message.peer_key &&
    prev.entities?.self_message == null &&
    message.entities?.self_message == null &&
    !prev.isCombo
}

val Message.isCombo: Boolean
  get() = (entities?.emotes?.singleOrNull()?.combo ?: 0) > 0
