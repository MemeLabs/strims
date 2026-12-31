// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.icu.text.SimpleDateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.chat.BodyNode
import gg.strims.app.chat.BodyNode.Kind
import gg.strims.app.chat.BodyPieces
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatMessage
import gg.strims.app.chat.chosenColor
import gg.strims.app.chat.formatBody
import gg.strims.app.chat.generatedColor
import gg.strims.app.chat.generatedDots
import gg.strims.app.chat.isCombo
import gg.strims.app.chat.shortenLink
import gg.strims.app.chat.trimMarks
import gg.strims.app.ui.Colors
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.MessageState
import gg.strims.ppspp.proto.UIConfig
import gg.strims.ppspp.proto.UIConfig.UserPresenceIndicator
import java.util.Date
import okio.ByteString

/** Someone named in the chat. */
data class ChatUser(val peerKey: ByteString, val nick: String)

/** What a message's text answers to; people are given with the message's author. */
class MessageActions(
  val onSelect: (List<ByteString>) -> Unit,
  val onUserMenu: (ChatUser) -> Unit,
  val onRepeat: (String) -> Unit,
)

private val LINE_HEIGHT = 22.4.sp
private const val DIMMED = 0.3f

private val chatTextStyle =
  TextStyle(
    color = Colors.text,
    fontSize = 12.8.sp,
    lineHeight = LINE_HEIGHT,
    // Lines with an emote taller than that grow to hold it.
    lineHeightStyle =
      LineHeightStyle(
        LineHeightStyle.Alignment.Center,
        LineHeightStyle.Trim.None,
        LineHeightStyle.Mode.Minimum,
      ),
  )

@Composable
fun ChatMessageView(
  item: ChatMessage,
  continued: Boolean,
  latest: Boolean,
  config: ChatConfig,
  self: ByteString?,
  dimmed: Boolean,
  actions: MessageActions,
) {
  val message = item.message
  val highlighted = config.highlights(message, self)
  val failed = item.state == MessageState.MESSAGE_STATE_FAILED
  val background =
    when {
      failed -> Colors.chatFailed
      highlighted -> Colors.chatHighlight
      message.peer_key == self -> Colors.chatSent
      config.ui.tagged_visibility && message.peer_key in config.tags -> Colors.chatTagged
      else -> Color.Transparent
    }
  val tag = config.tags[message.peer_key]?.color?.let(::tagColor)
  val frame =
    Modifier.padding(top = if (continued) 0.dp else 2.dp)
      .fillMaxWidth()
      .alpha(if (dimmed) DIMMED else 1f)
      .background(background)
      .drawBehind {
        if (tag != null) drawRect(tag, size = Size(4.dp.toPx(), size.height))
        if (highlighted) {
          drawRect(Colors.chatHighlightBorder, size = Size(size.width, 1.dp.toPx()))
          drawRect(Colors.chatHighlightBorder, Offset(0f, size.height - 1.dp.toPx()))
        }
        if (failed) drawRect(Colors.chatFailedBorder, Offset(size.width - 4.dp.toPx(), 0f))
      }
      .padding(start = 7.dp, top = 3.dp, end = 13.dp, bottom = 3.dp)
  if (config.ui.formatter_combo && message.isCombo) {
    Combo(message, latest, config, frame, if (dimmed) DIMMED else 1f, actions)
  } else {
    MessageText(message, continued, config, frame, if (dimmed) DIMMED else 1f, actions)
  }
}

@Composable
private fun MessageText(
  message: Message,
  continued: Boolean,
  config: ChatConfig,
  modifier: Modifier,
  alpha: Float,
  actions: MessageActions,
) {
  val density = LocalDensity.current
  val haptics = LocalHapticFeedback.current
  val currentActions by rememberUpdatedState(actions)
  var revealed by remember(message) { mutableStateOf(emptySet<Int>()) }
  val nodes = remember(message, config.ui) { message.formatBody(config.ui) }
  val emotes = rememberEmotes(nodes, config.ui)
  // By their sizes, which change with the room's assets.
  val places = emotes?.places()
  val rendered =
    remember(message, continued, config.ui, density, revealed, places, alpha) {
      MessageRenderer(
          message, nodes, places.orEmpty(), config, density, revealed, alpha,
          onSelect = { currentActions.onSelect(it) },
          onSpoiler = { revealed = if (it in revealed) revealed - it else revealed + it },
        )
        .render(!continued)
    }
  var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
  BasicText(
    rendered.text,
    modifier
      .pointerInput(rendered) {
        awaitEachGesture {
          val position = awaitLongPress() ?: return@awaitEachGesture
          val offset = layout?.letterAt(position) ?: return@awaitEachGesture
          val user = rendered.users.find { (range, _) -> offset in range }?.second
          if (user != null) {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            currentActions.onUserMenu(user)
            consumeUntilUp()
          }
        }
      }
      .drawBehind { layout?.let { l -> rendered.boxes.forEach { drawBox(l, it) } } },
    chatTextStyle,
    onTextLayout = { layout = it },
    inlineContent = rendered.inline,
  )
}

/**
 * Where a finger is held in place, or null when it moves or lifts first. Read
 * before the text's links, which take a press of any length as a tap.
 */
private suspend fun AwaitPointerEventScope.awaitLongPress(): Offset? {
  val down = awaitFirstDown(requireUnconsumed = false, PointerEventPass.Initial)
  val ended =
    withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
      do {
        val change = awaitPointerEvent(PointerEventPass.Initial).changes.find { it.id == down.id }
        val held =
          change != null &&
            change.pressed &&
            (change.position - down.position).getDistance() < viewConfiguration.touchSlop
      } while (held)
    }
  return if (ended == null) down.position else null
}

private suspend fun AwaitPointerEventScope.consumeUntilUp() {
  do {
    val changes = awaitPointerEvent(PointerEventPass.Initial).changes
    changes.forEach { it.consume() }
  } while (changes.any { it.pressed })
}

/** The letter under [position], where the layout itself gives the nearest place between two. */
private fun TextLayoutResult.letterAt(position: Offset): Int {
  val caret = getOffsetForPosition(position)
  return if (caret > 0 && position.x < getHorizontalPosition(caret, true)) caret - 1 else caret
}

/** A background behind part of a message's text. */
private data class Box(
  val range: IntRange,
  val color: Color,
  val radius: Dp,
  val indicator: Indicator? = null,
)

/** What says, before an author's name, which stream they watch. */
private class Indicator(val style: UserPresenceIndicator, val color: Color, val dots: List<Boolean>) {
  /** Its width on a line this tall. */
  val aspect =
    when (style) {
      UserPresenceIndicator.USER_PRESENCE_INDICATOR_DISABLED -> 0f
      UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR -> 0.15f
      UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT -> 0.85f
      UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY -> 1f
    }
}

private fun DrawScope.drawIndicator(indicator: Indicator, at: Offset, height: Float) {
  when (indicator.style) {
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DISABLED -> {}
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_BAR ->
      drawRoundRect(indicator.color, at, Size(height * indicator.aspect, height), CornerRadius(1.dp.toPx()))
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_DOT ->
      drawCircle(indicator.color, height * 0.3f, at + Offset(height / 2, height / 2))
    UserPresenceIndicator.USER_PRESENCE_INDICATOR_ARRAY ->
      indicator.dots.forEachIndexed { i, lit ->
        val step = height / 3
        val center = at + Offset((i / 3 + 0.5f) * step, (i % 3 + 0.5f) * step)
        drawCircle(if (lit) indicator.color else Colors.chatPresence, step * 0.35f, center)
      }
  }
}

private fun DrawScope.drawBox(layout: TextLayoutResult, box: Box) {
  if (box.range.last >= layout.layoutInput.text.length) return
  val first = layout.getLineForOffset(box.range.first)
  val last = layout.getLineForOffset(box.range.last)
  val height = LINE_HEIGHT.toPx()
  for (line in first..last) {
    val left = if (line == first) layout.getBoundingBox(box.range.first).left else layout.getLineLeft(line)
    val right = if (line == last) layout.getBoundingBox(box.range.last).right else layout.getLineRight(line)
    val center = (layout.getLineTop(line) + layout.getLineBottom(line)) / 2
    val rect = Rect(left, center - height / 2, right, center + height / 2)
    drawRoundRect(box.color, rect.topLeft, rect.size, CornerRadius(box.radius.toPx()))
    if (box.indicator != null && line == first) drawIndicator(box.indicator, rect.topLeft, rect.height)
  }
}

private class RenderedMessage(
  val text: AnnotatedString,
  val inline: Map<String, InlineTextContent>,
  val boxes: List<Box>,
  val users: List<Pair<IntRange, ChatUser>>,
)

/** Where an emote is drawn, and the room it takes up. */
private data class EmotePlace(val view: ULong, val size: DpSize)

/** A message's emotes while they're in the composition. */
private class MessageEmotes(private val pieces: BodyPieces, private val shown: List<ShownEmotes>) {
  /** By their entities; those the room can't show are left out. */
  fun places(): Map<BodyNode.Entity, EmotePlace> =
    pieces.places
      .mapNotNull { (node, place) ->
        val line = shown[place.first]
        val view = line.view(place.second)
        view?.let(line::size)?.let { node to EmotePlace(view, it) }
      }
      .toMap()
}

@Composable
private fun rememberEmotes(nodes: List<BodyNode>, ui: UIConfig): MessageEmotes? {
  val pieces = remember(nodes, ui.hidden_emotes) { BodyPieces(nodes, ui.hidden_emotes) }
  val room = LocalEmoteRoom.current ?: return null
  if (pieces.groups.isEmpty()) return null
  val show = emoteShow(ui)
  val shown = pieces.groups.map { remember(room, it, show) { ShownEmotes(room, it, show) } }
  return MessageEmotes(pieces, shown)
}

private class MessageRenderer(
  private val message: Message,
  private val nodes: List<BodyNode>,
  private val emotes: Map<BodyNode.Entity, EmotePlace>,
  private val config: ChatConfig,
  private val density: Density,
  private val revealed: Set<Int>,
  private val alpha: Float,
  private val onSelect: (List<ByteString>) -> Unit,
  private val onSpoiler: (Int) -> Unit,
) {
  private val text = AnnotatedString.Builder()
  private val inline = HashMap<String, InlineTextContent>()
  private val boxes = mutableListOf<Box>()
  private val users = mutableListOf<Pair<IntRange, ChatUser>>()
  private var spoilers = 0

  fun render(author: Boolean): RenderedMessage {
    if (config.ui.show_time) {
      text.withStyle(SpanStyle(color = Colors.chatTime, fontSize = 11.2.sp)) {
        append(formatTime(message.server_time, config.ui.timestamp_format) + " ")
      }
    }
    if (message.entities?.self_message != null) {
      text.withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
        append("*")
        author()
        append(" ")
        body(nodes)
        append("*")
      }
    } else {
      if (author) {
        chip(Colors.chatAuthor, presence()) {
          author()
          text.append(":")
        }
        text.append(" ")
      }
      body(nodes)
    }
    return RenderedMessage(text.toAnnotatedString(), inline, boxes, users)
  }

  private fun presence(): Indicator {
    val ref = message.viewed_listing
    val color =
      if (ref == null) Colors.chatPresence
      else
        ref.chosenColor?.let { Color(it or 0xFF000000.toInt()) }
          ?: ref.listing.generatedColor().let { (hue, saturation, lightness) ->
            Color.hsl(hue.toFloat() % 360, saturation / 100f, lightness / 100f)
          }
    return Indicator(config.ui.user_presence_indicator, color, ref?.listing.generatedDots())
  }

  private fun author() =
    user(ChatUser(message.peer_key, message.nick), listOf(message.peer_key), message.nick)

  private fun user(user: ChatUser, selects: List<ByteString>, label: String) {
    val start = text.length
    link("user", { onSelect(selects) }) { text.append(label) }
    users += (start until text.length) to user
  }

  private fun link(tag: String, onClick: () -> Unit, content: () -> Unit) =
    text.withLink(LinkAnnotation.Clickable(tag) { onClick() }) { content() }

  private fun chip(color: Color, indicator: Indicator? = null, content: () -> Unit) {
    val start = text.length
    space(if (indicator == null) 4.dp else with(density) { LINE_HEIGHT.toDp() } * indicator.aspect + 3.dp)
    content()
    space(4.dp)
    boxes += Box(start until text.length, color, 3.dp, indicator)
  }

  private fun space(width: Dp) = place(width, 1.dp, "\u00A0") {}

  private fun place(width: Dp, height: Dp, label: String, content: @Composable () -> Unit) {
    val id = "${inline.size}"
    val size = with(density) { Placeholder(width.toSp(), height.toSp(), PlaceholderVerticalAlign.Center) }
    inline[id] = InlineTextContent(size) { content() }
    text.appendInlineContent(id, label)
  }

  private fun body(nodes: List<BodyNode>, hidden: Boolean = false) {
    for (node in nodes) {
      when (node) {
        is BodyNode.Text -> text.append(node.text.replace(lineBreak, " "))
        is BodyNode.Entity -> entity(node, hidden)
      }
    }
  }

  private fun entity(node: BodyNode.Entity, hidden: Boolean) {
    val (kind, children) = node
    val content = { body(children, hidden) }
    if (hidden && kind != Kind.Spoiler && kind !is Kind.Emote) return content()
    when (kind) {
      is Kind.Link -> {
        // An address of another scheme could open anything on the device.
        if (!webLink.containsMatchIn(kind.url)) return content()
        val label = children.plainText()
        text.withLink(LinkAnnotation.Url(kind.url)) {
          withStyle(SpanStyle(color = Colors.link)) {
            append(if (config.ui.shorten_links) shortenLink(label) else label)
          }
        }
      }
      is Kind.Emote -> emote(node, kind.entity, hidden)
      is Kind.Nick -> {
        val nick = kind.entity
        val label = if (config.ui.normalize_alias_case) nick.nick else children.plainText().removePrefix("@")
        user(ChatUser(nick.peer_key, nick.nick), listOf(nick.peer_key, message.peer_key), "@$label")
      }
      Kind.Emoji -> text.withStyle(SpanStyle(fontSize = 28.sp)) { content() }
      Kind.Tag -> chip(Colors.chatTag, content = content)
      Kind.Code ->
        text.withStyle(SpanStyle(color = Color.Gray, fontFamily = FontFamily.Monospace)) {
          body(children.trimMarks('`'))
        }
      Kind.Spoiler -> {
        val id = spoilers++
        val show = id in revealed
        val start = text.length
        link("spoiler", { onSpoiler(id) }) {
          val inner = children.trimMarks('|')
          if (show) body(inner)
          else text.withStyle(SpanStyle(color = Color.Transparent)) { body(inner, hidden = true) }
        }
        if (text.length > start) boxes += Box(start until text.length, Color.Black, 0.dp)
      }
      Kind.GreenText -> text.withStyle(SpanStyle(color = Colors.chatGreenText)) { content() }
      Kind.Self -> content()
    }
  }

  private fun emote(node: BodyNode.Entity, emote: Entities.Emote, hidden: Boolean) {
    if (emote.name in config.ui.hidden_emotes) {
      val color = if (hidden) Color.Transparent else Colors.chatHiddenEmote
      return text.withStyle(SpanStyle(color = color)) { body(node.children, hidden) }
    }
    val (view, size) = emotes[node] ?: return body(node.children, hidden)
    val compact = config.ui.compact_emote_spacing
    // Compact, it takes up no height, and is a little above the middle of its line.
    val height = if (compact) 1.dp else size.height
    val rise = if (compact) size.height * -0.1f else 0.dp
    place(size.width, height, emote.code) {
      if (!hidden) EmoteView(view, size, emote.code, Modifier.offset(y = rise).wrapContentSize(unbounded = true), alpha)
    }
  }
}

/** As it's typed. */
private val Entities.Emote.code
  get() = (listOf(name) + modifiers).joinToString(":")

private val webLink = Regex("^https?://", RegexOption.IGNORE_CASE)
private val lineBreak = Regex("[\\n\\u000B\\u000C\\r\\u0085\\u2028\\u2029]")

private fun List<BodyNode>.plainText(): String =
  joinToString("") {
    when (it) {
      is BodyNode.Text -> it.text
      is BodyNode.Entity -> it.children.plainText()
    }
  }

/** The time in the web's (moment's) format, whose year, day and am/pm letters differ. */
internal fun formatTime(millis: Long, format: String): String {
  val pattern = format.replace('Y', 'y').replace('D', 'd').replace('A', 'a').ifBlank { "HH:mm" }
  val formatter =
    try {
      SimpleDateFormat(pattern)
    } catch (_: IllegalArgumentException) {
      SimpleDateFormat("HH:mm")
    }
  return formatter.format(Date(millis))
}

private val comboShadow = Shadow(Color.Black, Offset(2f, 2f), 2f)

@Composable
private fun Combo(
  message: Message,
  latest: Boolean,
  config: ChatConfig,
  modifier: Modifier,
  alpha: Float,
  actions: MessageActions,
) {
  val entity = message.entities?.emotes?.single() ?: return
  val nodes = remember(message, config.ui) { message.formatBody(config.ui) }
  val emotes = rememberEmotes(nodes, config.ui)?.places().orEmpty()
  val size =
    when (entity.combo) {
      in 0..4 -> 19.2.sp
      in 5..9 -> 24.sp
      in 10..19 -> 32.sp
      in 20..29 -> 48.sp
      in 30..49 -> 64.sp
      else -> 80.sp
    }
  val style = chatTextStyle.copy(lineHeight = 34.sp, shadow = comboShadow)
  Row(
    modifier.then(
      if (latest) Modifier.clickable(onClickLabel = tr(R.string.chat_joinCombo)) {
          actions.onRepeat(entity.code)
        }
      else Modifier
    ),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    val emote = emotes.values.singleOrNull()
    if (emote != null) {
      EmoteView(emote.view, emote.size, entity.code, alpha = alpha)
    } else {
      BasicText(entity.name, Modifier.padding(end = 3.dp), style)
    }
    BasicText("${entity.combo}", style = style.copy(fontSize = size, lineHeight = size, fontWeight = FontWeight.Bold))
    BasicText("x", Modifier.padding(horizontal = 3.dp), style)
    if (latest) {
      BasicText(tr(R.string.chat_hits).uppercase(), style = style.copy(fontStyle = FontStyle.Italic))
    } else {
      val weight = if (entity.combo >= 10) FontWeight.Bold else FontWeight.Normal
      BasicText(tr(R.string.chat_combo).uppercase(), style = style.copy(fontWeight = weight))
    }
  }
}

/** The colors a person can be tagged with. */
internal val tagColors =
  mapOf(
    "red" to Color.Red,
    "orange" to Color(0xFFFFA500),
    "green" to Color(0xFF008000),
    "purple" to Color(0xFF800080),
    "blue" to Color.Blue,
    "yellow" to Color.Yellow,
  )

private fun tagColor(name: String): Color? =
  tagColors[name.lowercase()]
    ?: try {
      Color(android.graphics.Color.parseColor(name))
    } catch (_: IllegalArgumentException) {
      null
    }
