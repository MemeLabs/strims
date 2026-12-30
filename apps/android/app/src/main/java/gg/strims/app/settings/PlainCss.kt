// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

import androidx.annotation.StringRes
import gg.strims.app.Phrase
import gg.strims.app.R

/**
 * What in [text] the app can't save as the CSS of a style sheet with pictures named [assets], if anything. What passes
 * means the same before and after the web UI's Sass and autoprefixer, and has nothing over which its chat would drop
 * the whole sheet.
 */
fun cssProblem(text: String, assets: Collection<String>): Phrase? {
  // Sass fills these in inside strings and comments too.
  if ("#{" in text) return refused(R.string.settings_chatStyle_badValue, "#{")
  val css = opaque.replace(text) { "${if (it.value.startsWith("/*")) COMMENT else OPAQUE}" }
  odd.find(css)?.let {
    return refused(R.string.settings_chatStyle_badCharacter, css.drop(it.range.first).take(20))
  }
  return rulesProblem(css.replace(betweenRules, "$1 "), ::ruleProblem)
    ?: cssUrls(text).firstOrNull { it !in assets }?.let { missingAsset(it) }
}

/** The names of the pictures [css] uses. */
fun cssUrls(css: String): List<String> =
  opaque.findAll(css).filter { it.value.startsWith("url") }.map { it.groupValues.drop(1).joinToString("") }.toList()

fun missingAsset(name: String): Phrase = refused(R.string.settings_chatStyle_badUrl, name)

private fun refused(@StringRes why: Int, part: String): Phrase =
  Phrase(
    why,
    "part" to part.replace(OPAQUE, '\u2026').replace("$COMMENT", "/*\u2026*/").replace(Regex("""\s+"""), " ").take(60),
  )

/** Stands for a string or a function's result. */
private const val OPAQUE = '\uE000'

/** Stands for what is in parentheses of its own, which only math has. */
private const val GROUP = '\uE001'

private val opaque =
  Regex(
    """(?<![\w-])url\(\s*(?:"([^"\\\n]*)"|'([^'\\\n]*)'|([^\s"'()\\$]+))\s*\)|""" +
      """"[^"\\\n]*(?:\\.[^"\\\n]*)*"|'[^'\\\n]*(?:\\.[^'\\\n]*)*'|/\*[\s\S]*?\*/"""
  )

/** Stands for a comment, which within a selector or a value isn't to Sass what it is to a browser. */
private const val COMMENT = '\uE002'

/** A pasted no-break space is part of a name to CSS, but a space to Kotlin and Android's regexes. */
private val odd = Regex("""[^\t\n\f\r -~$OPAQUE$COMMENT]""")
private val betweenRules = Regex("""(^|[{};])[\s$COMMENT]+""")

private val keyframes = Regex("""@keyframes\s+[a-zA-Z_][\w-]*""")
/** Chat drops a sheet with from or to. */
private val frame = Regex("""\d+(\.\d+)?%(\s*,\s*\d+(\.\d+)?%)*""")

private const val FEATURE = """\(\s*[a-z-]+\s*:\s*(\d+(\.\d+)?(px|em|rem)|(?!(and|not|null|or)\b)[a-z-]+)\s*\)"""
private val media = Regex("""@media\s*$FEATURE(\s+and\s+$FEATURE)*""")

private const val NTH = """nth-(last-)?child\(\s*(odd|even|\d+|-?\d*n(\s*[+-]\s*\d+)?)\s*\)"""
private const val PART = """(\.[a-zA-Z_][\w-]*|:(hover|active|(first|last|only)-child|$NTH))"""
private val selector = Regex("""\.this$PART*((\s*[>+~]\s*|\s+)$PART+)*(::?(before|after))?""")

private val declaration = Regex("""(--[\w-]+|[a-z][a-z-]*)\s*:\s*([^!]+?)\s*(!\s*important)?""")

/** Properties the web UI adds a browser's own name for, there and in a transition. */
private val prefixed =
  Regex(
    "(appearance|background-clip|border-image|box-decoration-break|break|columns?|(print-)?color-adjust|" +
      "initial-letter|mask|object|tab-size|text-align-last|text-decoration|text-emphasis|text-size-adjust|" +
      "user-select)(-.*)?"
  )

private val math = setOf("calc", "min", "max", "clamp")

/** Sass has its own of these for colors. */
private val ofNumbers =
  ("rgb rgba hsl hsla hwb lab lch oklab oklch blur brightness contrast grayscale hue-rotate invert opacity " +
      "saturate sepia")
    .split(' ')
private val functions =
  ("matrix matrix3d perspective drop-shadow cubic-bezier steps linear rotate rotateX rotateY rotateZ rotate3d " +
      "scale scaleX scaleY scaleZ scale3d skew skewX skewY translate translateX translateY translateZ " +
      "translate3d linear-gradient radial-gradient conic-gradient repeating-linear-gradient " +
      "repeating-radial-gradient repeating-conic-gradient circle ellipse inset polygon path var")
    .split(' ')

private val innermost = Regex("""([\w-]*)\(([^()]*)\)""")

private const val NUMBER = """-?(\d+(\.\d+)?|\.\d+)(e-?\d+)?(%|[a-zA-Z]+)?"""
private val token = Regex("""$NUMBER|-{0,2}[a-zA-Z_][\w-]*|#[\da-fA-F]{3,8}|$OPAQUE""")
private val separator = Regex("""\s*[,/]\s*|\s+""")

/** Sass divides by what a function gives, and refuses to divide a color. */
private val division = Regex("""($OPAQUE|#[\da-fA-F]+)\s*/|/\s*[$OPAQUE#]""")

/** Words Sass reads, or the web UI adds a browser's own name for. */
private val reserved =
  "and or not null true false fill fill-available fit-content max-content min-content stretch".split(' ')

private const val OPERAND = "($NUMBER|[$OPAQUE$GROUP])"
private const val SUM = """$OPERAND((\s+[+-]\s+|\s*[*/]\s*)$OPERAND)*"""
private val sums = Regex("""\s*$SUM(\s*,\s*$SUM)*\s*""")
private val startsWithNumber = Regex("""\s*($NUMBER|$OPAQUE)([\s,/][\s\S]*)?""")

private fun rulesProblem(css: String, ruleProblem: (String, String) -> Phrase?): Phrase? {
  var rest = css.trim()
  while (rest.isNotEmpty()) {
    val open = rest.indexOf('{')
    var depth = 0
    val close =
      rest.indices.firstOrNull {
        if (rest[it] == '{') depth++ else if (rest[it] == '}') depth--
        it >= open && depth == 0
      }
    if (open < 0 || close == null) return refused(R.string.settings_chatStyle_badBraces, rest)
    ruleProblem(rest.substring(0, open).trim(), rest.substring(open + 1, close))?.let {
      return it
    }
    rest = rest.substring(close + 1).trim()
  }
  return null
}

private fun ruleProblem(head: String, body: String): Phrase? =
  when {
    keyframes.matches(head) -> rulesProblem(body, ::frameProblem)
    media.matches(head) -> rulesProblem(body, ::styleProblem)
    head.startsWith("@") -> refused(R.string.settings_chatStyle_badAtRule, head)
    else -> styleProblem(head, body)
  }

private fun frameProblem(head: String, body: String): Phrase? =
  if (frame.matches(head)) declarationsProblem(body) else refused(R.string.settings_chatStyle_badFrame, head)

private fun styleProblem(head: String, body: String): Phrase? =
  head
    .split(',')
    .map(String::trim)
    .firstOrNull { !selector.matches(it) }
    ?.let { refused(R.string.settings_chatStyle_badSelector, it) } ?: declarationsProblem(body)

private fun declarationsProblem(body: String): Phrase? =
  body.split(';').map(String::trim).filter(String::isNotEmpty).firstNotNullOfOrNull(::declarationProblem)

private fun declarationProblem(text: String): Phrase? {
  val (property, value) =
    declaration.matchEntire(text)?.destructured ?: return refused(R.string.settings_chatStyle_badDeclaration, text)
  return when {
    prefixed.matches(property) -> refused(R.string.settings_chatStyle_badProperty, property)
    property == "position" && value != "relative" && value != "absolute" ->
      refused(R.string.settings_chatStyle_badPosition, value)
    !isValue(value) -> refused(R.string.settings_chatStyle_badValue, value)
    else -> null
  }
}

/** Puts [OPAQUE] in each function's place, from the innermost out. */
private fun isValue(text: String): Boolean {
  var value = text
  while (true) {
    val call = innermost.find(value) ?: return isList(value)
    val (name, args) = call.destructured
    val good =
      when (name) {
        "",
        in math -> sums.matches(args)
        in ofNumbers -> startsWithNumber.matches(args) && isList(args)
        in functions -> isList(args)
        else -> false
      }
    if (!good) return false
    value = value.replaceRange(call.range, "${if (name.isEmpty()) GROUP else OPAQUE}")
  }
}

/** Whether [value] is words and numbers with spaces, commas or slashes between them. */
private fun isList(value: String) =
  !division.containsMatchIn(value) &&
    value.trim().split(separator).all { token.matches(it) && it !in reserved && !prefixed.matches(it) }
