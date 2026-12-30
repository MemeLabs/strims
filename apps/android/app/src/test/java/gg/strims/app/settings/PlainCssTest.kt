// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

import org.junit.Assert.assertEquals
import org.junit.Test

class PlainCssTest {
  @Test
  fun `CSS that Sass leaves as it is can be saved`() {
    val plain =
      listOf(
        "",
        "/* nothing yet */",
        ".this::before { content: \"${"a".repeat(100_000)}\\\\e\"; }",
        ".this { transform: scaleX(-1); }",
        ".this, .this:hover { color: rebeccapurple !important }",
        ".this > .chat__emote:not(.a):nth-child(2n + 1)::after { content: \"a; { // \"; }",
        ".this { margin: -5px auto 0 -0.5em; font: 12px/1.5 sans-serif; }",
        ".this { background: url(RedCard) no-repeat, url('Red Card') 50% 50% / cover; }",
        ".this { background-image: linear-gradient(90deg, rgba(255, 0, 0, 0.5) 0%, #fff 100%); }",
        ".this { color: rgb(0 0 0 / 50%); filter: hue-rotate(90deg) drop-shadow(0 0 2px #000a); }",
        ".this { width: calc((100% - 10px) * 2 + min(1px, 2vw)); left: calc(-1 * var(--width)); }",
        ".this { --speed: 2s; animation: spin var(--speed) cubic-bezier(0.1, -0.6, 0.2, 0) infinite, slide 1s; }",
        ".this{animation:ree 200ms 5}@keyframes ree{0%{transform:translateX(0)}50.5%,to{transform:translateX(3px)}}",
        "@media (min-width: 100px) and (prefers-reduced-motion: no-preference) { .this { opacity: 0.5; } }",
      )
    assertEquals(emptyList<String>(), plain.filterNot(::isPlainCss))
  }

  @Test
  fun `what the web UI would compile to something else can't`() {
    val other =
      listOf(
        // Sass's syntax.
        ".this { &:hover { color: red; } }",
        ".this { .a { color: red; } }",
        ".this { font: { family: serif; } }",
        "\$a: 1px; .this { top: \$a; }",
        ".this { content: \"#{1 + 1}\"; }",
        "/* #{1 + 1} */ .this { top: 0; }",
        "// a note\n.this { top: 0; }",
        ".this { top: 0; // a note\n }",
        "@mixin a { top: 0; }",
        ".this { @include a; }",
        ".this { @extend .a; }",
        "%a { top: 0; }",
        "@use \"sass:math\"; .this { top: math.div(1px, 2); }",
        "@import url(a);",
        "@if true { .this { top: 0; } }",
        // Sass's arithmetic and functions.
        ".this { top: 1px + 2px; }",
        ".this { top: 3px - 2px; }",
        ".this { top: 3px-2px; }",
        ".this { top: 1px*2; }",
        ".this { top: (1px); }",
        ".this { top: 5 % 3; }",
        ".this { top: calc(1px)/2; }",
        ".this { top: 4px / max(1, 2); }",
        ".this { color: #fff / 2; }",
        ".this { color: rgba(#fff, 0.5); }",
        ".this { color: rgba(red, 0.5); }",
        ".this { color: invert(#fff); }",
        ".this { color: lighten(red, 10%); }",
        ".this { width: percentage(0.5); }",
        ".this { top: if(true, 1px, 2px); }",
        ".this { top: null; }",
        // Autoprefixer's work.
        ".this { mask: url(a); }",
        ".this { mask-image: url(a); }",
        ".this { user-select: none; }",
        ".this { background-image: image-set(\"a\" 1x); }",
        // Not CSS.
        ".this { top: 0; ",
        ".this { top: 0; } }",
        ".this { top }",
        ".this { content: \"a; }",
        ".this { top: calc(1px+2px); }",
        ".this { top: calc(1px + ); }",
        "top: 0;",
        "> .this { top: 0; }",
        ".this > { top: 0; }",
        "/* .this { top: 0; }",
      )
    assertEquals(emptyList<String>(), other.filter(::isPlainCss))
  }
}
