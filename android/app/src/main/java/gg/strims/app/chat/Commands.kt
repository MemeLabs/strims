// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

/** The commands the composer suggests. */
val ROOM_COMMANDS =
  listOf(
    "me", "message", "msg", "ignore", "unignore", "highlight", "unhighlight", "maxlines", "mute",
    "unmute", "timestampformat", "tag", "untag", "resetconfig", "exit", "hideemote", "unhideemote",
    "spoiler",
  )

private val WHISPER_ALIASES = setOf("w", "message", "msg", "tell", "t", "notify")

/** A slash command's name, and what follows it. */
data class Command(val name: String, private val rest: String) {
  /** The command's [n] arguments: words, but for the last, which is all the rest. */
  fun args(n: Int): List<String> {
    val words = rest.split(" ", limit = n)
    return words + List(n - words.size) { "" }
  }
}

fun parseCommand(body: String): Command? {
  if (!body.startsWith("/")) return null
  val name = body.substringBefore(' ').drop(1).lowercase()
  return Command(if (name in WHISPER_ALIASES) "whisper" else name, body.substringAfter(' ', ""))
}
