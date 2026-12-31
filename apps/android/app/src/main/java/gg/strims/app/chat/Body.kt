// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

import gg.strims.app.node.EmotePiece
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.UIConfig
import java.util.IdentityHashMap

/** A message's body as text and the entities in it, each around its own nodes. */
sealed interface BodyNode {
  data class Text(val text: String) : BodyNode

  data class Entity(val kind: Kind, val children: List<BodyNode>) : BodyNode

  sealed interface Kind {
    data class Link(val url: String) : Kind

    data class Emote(val entity: Entities.Emote) : Kind

    data class Nick(val entity: Entities.Nick) : Kind

    data object Emoji : Kind

    data object Tag : Kind

    data object Code : Kind

    data object Spoiler : Kind

    data object GreenText : Kind

    /** What a `/me` message says; the rest of its body isn't shown. */
    data object Self : Kind
  }
}

/**
 * Wraps a body's nodes in entities, whose bounds count code points. An
 * entity that starts or ends within one already placed is dropped.
 */
private class BodyFormatter(private val body: String) {
  private val length = body.codePointCount(0, body.length)
  private val bounds = mutableListOf(0, length)
  val nodes = mutableListOf<BodyNode>(BodyNode.Text(body))

  private fun slice(start: Int, end: Int): BodyNode.Text {
    val from = body.offsetByCodePoints(0, start)
    return BodyNode.Text(body.substring(from, body.offsetByCodePoints(from, end - start)))
  }

  /** The node that starts at [offset], splitting the text around it; null within an entity. */
  private fun split(offset: Int): Int? {
    val i = bounds.indexOfLast { it <= offset }
    if (bounds[i] == offset) return i
    if (nodes[i] !is BodyNode.Text) return null
    nodes[i] = slice(bounds[i], offset)
    nodes.add(i + 1, slice(offset, bounds[i + 1]))
    bounds.add(i + 1, offset)
    return i + 1
  }

  fun insert(kind: BodyNode.Kind, bounds: Entities.Bounds?) {
    if (bounds == null || bounds.start < 0 || bounds.end > length || bounds.start >= bounds.end) return
    val start = split(bounds.start) ?: return
    val end = split(bounds.end) ?: return
    val span = nodes.subList(start, end)
    val children = span.toList()
    span.clear()
    nodes.add(start, BodyNode.Entity(kind, children))
    this.bounds.subList(start + 1, end).clear()
  }
}

fun Message.formatBody(config: UIConfig): List<BodyNode> {
  val entities = entities ?: return listOf(BodyNode.Text(body))
  val f = BodyFormatter(body)
  entities.code_blocks.forEach { f.insert(BodyNode.Kind.Code, it.bounds) }
  entities.links.forEach { f.insert(BodyNode.Kind.Link(it.url), it.bounds) }
  if (config.formatter_emote) {
    entities.emotes.forEach { f.insert(BodyNode.Kind.Emote(it), it.bounds) }
    entities.emojis.forEach { f.insert(BodyNode.Kind.Emoji, it.bounds) }
  }
  entities.nicks.forEach { f.insert(BodyNode.Kind.Nick(it), it.bounds) }
  entities.tags.forEach { f.insert(BodyNode.Kind.Tag, it.bounds) }
  if (!config.disable_spoilers) entities.spoilers.forEach { f.insert(BodyNode.Kind.Spoiler, it.bounds) }
  if (config.formatter_green) f.insert(BodyNode.Kind.GreenText, entities.green_text?.bounds)
  if (entities.self_message != null) {
    f.insert(BodyNode.Kind.Self, entities.self_message.bounds)
    return f.nodes.filter { it is BodyNode.Entity && it.kind == BodyNode.Kind.Self }.ifEmpty { f.nodes }
  }
  return f.nodes
}

/**
 * The elements the web makes of a body, those in one element a group: an emote's style can depend on what is right
 * beside it. Only groups with an emote are kept.
 */
class BodyPieces(nodes: List<BodyNode>, hiddenEmotes: Collection<String>) {
  val groups = mutableListOf<List<EmotePiece>>()
  private val placed = IdentityHashMap<BodyNode.Entity, Pair<Int, Int>>()

  /** The group of each emote shown, and its place in it. */
  val places: Map<BodyNode.Entity, Pair<Int, Int>>
    get() = placed

  init {
    add(nodes, hiddenEmotes.toSet())
  }

  private fun add(nodes: List<BodyNode>, hidden: Set<String>) {
    val siblings = nodes.filterIsInstance<BodyNode.Entity>()
    val pieces = siblings.map { it.kind.piece(hidden) }
    if (pieces.any { it is EmotePiece.Emote }) {
      siblings.forEachIndexed { i, node -> if (pieces[i] is EmotePiece.Emote) placed[node] = groups.size to i }
      groups += pieces
    }
    for (node in siblings) if (node.kind !is BodyNode.Kind.Emote) add(node.children, hidden)
  }
}

private fun BodyNode.Kind.piece(hidden: Set<String>): EmotePiece {
  val name =
    when (this) {
      is BodyNode.Kind.Emote -> {
        if (entity.name !in hidden) return EmotePiece.Emote(entity.name, entity.modifiers)
        "chat__hidden_emote"
      }
      is BodyNode.Kind.Link -> "chat__message__link"
      is BodyNode.Kind.Nick -> "chat__message__nick"
      BodyNode.Kind.Emoji -> "chat__emoji"
      BodyNode.Kind.Tag -> "chat__message__tag"
      BodyNode.Kind.Code -> "chat__message__code"
      BodyNode.Kind.Spoiler -> "chat__message__spoiler"
      BodyNode.Kind.GreenText -> "chat__message__greentext"
      BodyNode.Kind.Self -> "chat__message__self"
    }
  return EmotePiece.Element(listOf(name))
}

/** The nodes less the [mark]s and spaces around them that a spoiler's or code's syntax takes. */
fun List<BodyNode>.trimMarks(mark: Char): List<BodyNode> {
  val trim = { c: Char -> c == mark || c.isWhitespace() }
  val nodes = toMutableList()
  (nodes.firstOrNull() as? BodyNode.Text)?.let { nodes[0] = BodyNode.Text(it.text.trimStart(trim)) }
  (nodes.lastOrNull() as? BodyNode.Text)?.let {
    nodes[nodes.lastIndex] = BodyNode.Text(it.text.trimEnd(trim))
  }
  return nodes
}

private const val LINK_SHORTEN_THRESHOLD = 75
private const val LINK_SHORTEN_AFFIX = 35

fun shortenLink(text: String): String =
  if (text.length <= LINK_SHORTEN_THRESHOLD) text
  else text.take(LINK_SHORTEN_AFFIX) + "\u2026" + text.takeLast(LINK_SHORTEN_AFFIX)
