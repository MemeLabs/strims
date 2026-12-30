// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

/**
 * Whether [text] is CSS that means the same before and after the web UI's Sass and autoprefixer. It refuses what it
 * doesn't know, some of it right.
 */
fun isPlainCss(text: String): Boolean {
  // Sass fills these in inside strings and comments too.
  if ("#{" in text) return false
  val css =
    opaque.replace(text) {
      when {
        it.value.startsWith("/*") -> " "
        it.value.startsWith("url") -> "url($OPAQUE)"
        else -> "$OPAQUE"
      }
    }
  return areRules(css, ::isRule)
}

/** Stands for a string or a function's result. */
private const val OPAQUE = '\uE000'

/** Stands for what is in parentheses of its own, which only math has. */
private const val GROUP = '\uE001'

private val opaque =
  Regex(
    """"[^"\\\n]*(?:\\.[^"\\\n]*)*"|'[^'\\\n]*(?:\\.[^'\\\n]*)*'|/\*[\s\S]*?\*/|""" +
      """(?<![\w-])url\(\s*[^\s"'()\\$]+\s*\)"""
  )

private val keyframes = Regex("""@keyframes\s+[a-zA-Z_][\w-]*""")
private val frame = Regex("""(from|to|\d+(\.\d+)?%)(\s*,\s*(from|to|\d+(\.\d+)?%))*""")
private val group = Regex("""@(media|supports)\s(?!.*\s-\s)[\w\s():,.-]+""")

private val selector = Regex("""[.#:*\[\w][\w\s.#:*\[\]()>+~,=^|$OPAQUE-]*(?<![>+~,\s])""")
private val badCombinator = Regex("""[>+~,(]\s*[>+~,]""")

private val declaration = Regex("""(-{0,2}[a-zA-Z][\w-]*)\s*:\s*([^!]+?)\s*(!\s*important)?""")

/** What the web UI adds a browser's own name for. */
private val prefixed =
  Regex(
    "(mask|user-select|appearance|box-decoration-break|background-clip|(print-)?color-adjust|text-emphasis|" +
      "text-decoration|text-size-adjust|initial-letter)(-.*)?"
  )

private val math = setOf("calc", "min", "max", "clamp")

/** Sass has its own of these for colors. */
private val ofNumbers =
  setOf(
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch",
    "blur", "brightness", "contrast", "grayscale", "hue-rotate", "invert", "opacity", "saturate", "sepia",
  )
private val functions =
  setOf(
    "matrix", "matrix3d", "perspective", "drop-shadow", "cubic-bezier", "steps", "linear",
    "rotate", "rotateX", "rotateY", "rotateZ", "rotate3d", "scale", "scaleX", "scaleY", "scaleZ", "scale3d",
    "skew", "skewX", "skewY", "translate", "translateX", "translateY", "translateZ", "translate3d",
    "linear-gradient", "radial-gradient", "conic-gradient",
    "repeating-linear-gradient", "repeating-radial-gradient", "repeating-conic-gradient",
    "circle", "ellipse", "inset", "polygon", "path", "url", "var",
  )

private val innermost = Regex("""([\w-]*)\(([^()]*)\)""")

private const val NUMBER = """-?(\d+(\.\d+)?|\.\d+)(e-?\d+)?(%|[a-zA-Z]+)?"""
private val token = Regex("""$NUMBER|-{0,2}[a-zA-Z_][\w-]*|#[\da-fA-F]{3,8}|$OPAQUE""")
private val separator = Regex("""\s*[,/]\s*|\s+""")

/** Sass divides by what a function gives, and refuses to divide a color. */
private val division = Regex("""($OPAQUE|#[\da-fA-F]+)\s*/|/\s*[$OPAQUE#]""")

/** Words Sass reads, or the web UI adds a browser's own name for. */
private val reserved = setOf("and", "or", "not", "null", "true", "false", "stretch", "fill-available")

private const val OPERAND = "($NUMBER|[$OPAQUE$GROUP])"
private const val SUM = """$OPERAND((\s+[+-]\s+|\s*[*/]\s*)$OPERAND)*"""
private val sums = Regex("""\s*$SUM(\s*,\s*$SUM)*\s*""")
private val startsWithNumber = Regex("""\s*($NUMBER|$OPAQUE)([\s,/][\s\S]*)?""")

private fun areRules(css: String, isRule: (String, String) -> Boolean): Boolean {
  var rest = css.trim()
  while (rest.isNotEmpty()) {
    val open = rest.indexOf('{')
    if (open < 0) return false
    var depth = 0
    val close =
      (open..rest.lastIndex).firstOrNull {
        if (rest[it] == '{') depth++ else if (rest[it] == '}') depth--
        depth == 0
      } ?: return false
    if (!isRule(rest.substring(0, open).trim(), rest.substring(open + 1, close))) return false
    rest = rest.substring(close + 1).trim()
  }
  return true
}

private fun isRule(head: String, body: String): Boolean =
  when {
    keyframes.matches(head) -> areRules(body) { h, b -> frame.matches(h) && areDeclarations(b) }
    group.matches(head) -> areRules(body, ::isRule)
    else -> selector.matches(head) && !badCombinator.containsMatchIn(head) && areDeclarations(body)
  }

private fun areDeclarations(body: String): Boolean =
  '{' !in body && body.split(';').all { it.isBlank() || isDeclaration(it.trim()) }

private fun isDeclaration(text: String): Boolean {
  val (property, value) = declaration.matchEntire(text)?.destructured ?: return false
  return !prefixed.matches(property) && isValue(value)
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
  !division.containsMatchIn(value) && value.trim().split(separator).all { token.matches(it) && it !in reserved }
