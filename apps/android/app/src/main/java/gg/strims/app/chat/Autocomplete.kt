// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.chat

data class Suggestion(val type: Type, val value: String) {
  enum class Type { Member, Tag, Command, Emote, Modifier }

  val substitution: String
    get() =
      when (type) {
        Type.Command -> "/$value"
        Type.Modifier -> ":$value"
        else -> value
      }
}

/** What the word at a composer's cursor may complete to, in the order shown. */
data class Completion(
  val suggestions: List<Suggestion>,
  private val query: String,
  private val start: Int,
  private val end: Int,
  private val prefix: String,
  private val suffix: String,
) {
  /** Whether a suggestion would change what is typed. */
  val useful: Boolean
    get() = suggestions.any { it.substitution != query }

  /** The text with the suggestion in, and the cursor's place after it. */
  fun apply(text: String, suggestion: Suggestion): Pair<String, Int> {
    val lead = if (suggestion.type == Suggestion.Type.Modifier) "" else prefix
    val insert = lead + suggestion.substitution + suffix
    return text.replaceRange(start, end, insert) to start + insert.length
  }
}

// A word character before `:` or `@`, the space before the query, the mark
// that starts it, the query, and the space after it.
private val LEFT = Regex("""(\w(?=[:@]))?((\s*)([:@]|^/)?(\w*)(\s*))$""")
private val RIGHT = Regex("""^(\s*)(\w*)""")
private const val MAX_SUGGESTIONS = 10

fun complete(
  text: String,
  cursor: Int,
  members: Collection<String>,
  assets: RoomAssets,
  commands: List<String>,
): Completion? {
  val left = LEFT.find(text.substring(0, cursor)) ?: return null
  val right = RIGHT.find(text.substring(cursor)) ?: return null
  val (context, delta, prefix, mark, queryStart, spaceBefore) = left.destructured
  val (spaceAfter, queryEnd) = right.destructured
  val spaced = spaceBefore.isNotEmpty() || spaceAfter.isNotEmpty()
  val query = queryStart + if (spaced) "" else queryEnd
  if (mark.isEmpty() && query.isEmpty()) return null

  val start = cursor - delta.length
  val before = text.substring(0, start)
  // The word before the query: an emote takes modifiers, a link nothing.
  val word = before.substringAfterLast(' ')
  val afterEmote =
    (prefix.isNotEmpty() || mark.isNotEmpty()) &&
      word.split(':').let { it[0] in assets.emotes && it.drop(1).all(assets.modifiers::contains) }
  if (context.isNotEmpty() && !afterEmote) return null
  if (before.count { it == '`' } % 2 == 1) return null
  if (prefix.isEmpty() && "://" in word) return null

  val emotes = Suggestion.Type.Emote to assets.emotes.keys
  val modifiers = Suggestion.Type.Modifier to if (afterEmote) assets.modifiers else emptyList()
  val people = Suggestion.Type.Member to members
  val sources: List<Pair<Suggestion.Type, Collection<String>>> =
    when (mark) {
      ":" -> if (context.isEmpty()) listOf(modifiers, emotes) else listOf(modifiers)
      "@" -> if (context.isEmpty()) listOf(people) else emptyList()
      "/" -> listOf(Suggestion.Type.Command to commands)
      else -> listOf(modifiers, emotes, people, Suggestion.Type.Tag to assets.tags.keys)
    }
  val needle = query.lowercase()
  val suggestions =
    sources
      .flatMap { (type, values) ->
        values
          .distinct()
          .filter { if (mark.isEmpty()) it.startsWith(needle, true) else it.contains(needle, true) }
          .sortedWith(compareBy({ !it.startsWith(needle, true) }, { it.lowercase() }))
          .map { Suggestion(type, it) }
      }
      .take(MAX_SUGGESTIONS)
  if (suggestions.isEmpty()) return null
  val end = if (spaced) cursor - spaceBefore.length else cursor + queryEnd.length
  return Completion(suggestions, query, start, end, prefix, if (spaced) "" else " ")
}
