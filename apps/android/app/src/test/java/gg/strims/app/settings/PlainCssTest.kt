// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

import gg.strims.app.Phrase
import gg.strims.app.R
import org.junit.Assert.assertEquals
import org.junit.Test

class PlainCssTest {
  private fun problem(css: String) = cssProblem(css, listOf("RedCard", "Red Card"))

  @Test
  fun `CSS that the web UI leaves as it is and shows can be saved`() {
    val plain =
      listOf(
        "",
        "/* nothing yet */",
        "/* a */ .this { /* b */ top: 0; /* c */ /* d */ left: 0; } /* e */ .this:hover { top: 1px; }",
        ".this::before { content: \"${"a".repeat(100_000)}\\\\e\"; }",
        ".this { transform: scaleX(-1); }",
        "/* \u00a0 */ .this::after { content: \"\u00a0\u201c\"; }",
        ".this, .this:hover { color: rebeccapurple !important }",
        ".this > .chat__emote:nth-child(2n + 1)::after { content: \"a; { // \"; position: absolute; }",
        ".this { margin: -5px auto 0 -0.5em; font: 12px/1.5 sans-serif; }",
        ".this { background: url(RedCard) no-repeat, url('Red Card') 50% 50% / cover; }",
        ".this { background-image: linear-gradient(90deg, rgba(255, 0, 0, 0.5) 0%, #fff 100%); }",
        ".this { color: rgb(0 0 0 / 50%); filter: hue-rotate(90deg) drop-shadow(0 0 2px #000a); }",
        ".this { width: calc((100% - 10px) * 2 + min(1px, 2vw)); left: calc(-1 * var(--width)); }",
        ".this { --speed: 2s; animation: spin var(--speed) cubic-bezier(0.1, -0.6, 0.2, 0) infinite, slide 1s; }",
        ".this{animation:ree 200ms 5}@keyframes ree{0%{transform:translateX(0)}50.5%,100%{transform:translateX(3px)}}",
        "@media (min-width: 100px) and (prefers-reduced-motion: no-preference) { .this { opacity: 0.5; } }",
      )
    assertEquals(emptyList<String>(), plain.filter { problem(it) != null })
  }

  @Test
  fun `other CSS is refused for what is wrong with it`() {
    val refused =
      mapOf(
        R.string.settings_chatStyle_badSelector to
          listOf(
            "\$a: 1px; .this { top: \$a; }",
            "// a note\n.this { top: 0; }",
            "%a { top: 0; }",
            "> .this { top: 0; }",
            ".this > { top: 0; }",
            "/* .this { top: 0; }",
            // Chat drops the sheet.
            ".a { top: 0; }",
            ".this, .a { top: 0; }",
            ".this:not(.a) { top: 0; }",
            // Sass puts a space there.
            ".this/**/.a { top: 0; }",
            // Autoprefixer's work.
            ".this::placeholder { top: 0; }",
          ),
        R.string.settings_chatStyle_badAtRule to
          listOf(
            "@mixin a { top: 0; }",
            "@use \"sass:math\"; .this { top: math.div(1px, 2); }",
            "@if true { .this { top: 0; } }",
            "@supports (position: sticky) { .this { top: 0; } }",
            "@media (hover: not) { .this { top: 0; } }",
          ),
        R.string.settings_chatStyle_badFrame to listOf("@keyframes a { from { top: 0; } 100% { top: 1px; } }"),
        R.string.settings_chatStyle_badBraces to
          listOf("@import url(a);", ".this { top: 0; ", ".this { top: 0; } }", "top: 0;"),
        R.string.settings_chatStyle_badDeclaration to
          listOf(
            ".this { &:hover { color: red; } }",
            ".this { .a { color: red; } }",
            ".this { top: 0; // a note\n }",
            ".this { @include a; }",
            ".this { @extend .a; }",
            ".this { top }",
            ".this { -webkit-transform: none; }",
          ),
        R.string.settings_chatStyle_badProperty to
          listOf(
            ".this { mask: none; }",
            ".this { mask-image: none; }",
            ".this { user-select: none; }",
            ".this { columns: 2; }",
          ),
        R.string.settings_chatStyle_badCharacter to
          listOf(
            // To CSS a no-break space is part of the class's name.
            ".this\u00a0{ top: 0; }",
            "\u00a0.this { top: 0; }",
            ".this { content: \u201ca\u201d; }",
          ),
        R.string.settings_chatStyle_badPosition to listOf(".this { position: fixed; }"),
        R.string.settings_chatStyle_badUrl to
          listOf(".this { background: url(Other); }", ".this { background: url(\"https://example.com/a.png\"); }"),
        R.string.settings_chatStyle_badValue to
          listOf(
            "/* #{1 + 1} */ .this { top: 0; }",
            ".this { content: \"#{1 + 1}\"; }",
            ".this { font: { family: serif; } }",
            ".this { top: 1px + 2px; }",
            ".this { top: 3px - 2px; }",
            ".this { top: 3px-2px; }",
            ".this { top: 1px*2; }",
            ".this { top: (1px); }",
            ".this { top: 5 % 3; }",
            ".this { top: calc(1px)/2; }",
            ".this { top: 4px / max(1, 2); }",
            ".this { top: calc(1px+2px); }",
            ".this { top: calc(1px + ); }",
            ".this { color: #fff / 2; }",
            ".this { color: rgba(#fff, 0.5); }",
            ".this { color: rgba(red, 0.5); }",
            ".this { color: invert(#fff); }",
            ".this { color: lighten(red, 10%); }",
            ".this { top: if(true, 1px, 2px); }",
            ".this { top: null; }",
            ".this { margin: 3px/**/-2px; }",
            ".this { transition: mask 1s; }",
            ".this { width: stretch; }",
            ".this { content: \"a; }",
            ".this { background-image: image-set(\"a\" 1x); }",
          ),
      )
    for ((why, sheets) in refused) {
      assertEquals(emptyList<String>(), sheets.filter { (problem(it) as? Phrase.Message)?.id != why })
    }
  }

  @Test
  fun `a refusal quotes the part to change`() {
    assertEquals(Phrase(R.string.settings_chatStyle_badSelector, "part" to ".a"), problem(".this, .a { top: 0; }"))
    assertEquals(
      Phrase(R.string.settings_chatStyle_badValue, "part" to "calc(1px) + 1px"),
      problem(".this { top: 0; left: calc(1px)\n + 1px; }"),
    )
  }
}
