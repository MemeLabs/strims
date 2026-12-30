// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";
import { readFileSync } from "fs";
import { join } from "path";

import { sanitizeStyleSheet } from "./modifierCSS";

const uris = new Map([["a.png", "blob:a"]]);
const sanitize = (css: string) => sanitizeStyleSheet(css, "chat", "m", uris).join("\n");

const list = (name: string) =>
  JSON.parse(
    readFileSync(join(__dirname, "../../../crates/strims-emote/tests/data", name), "utf8")
  ) as { accepted: string[]; refused: string[] };

describe("sanitizeStyleSheet", () => {
  // A rule of its own, to tell a sheet with nothing in it from a refused one.
  const refuses = (css: string) => sanitize(`.this { top: 1px } ${css}`) === "";

  it("accepts and refuses the selectors the native renderer does", () => {
    const { accepted, refused } = list("selectors.json");
    assert.deepStrictEqual(
      accepted.filter((css) => refuses(`${css} {}`)),
      []
    );
    assert.deepStrictEqual(
      refused.filter((css) => !refuses(`${css} {}`)),
      []
    );
  });

  it("accepts and refuses the sheets the native renderer does", () => {
    const { accepted, refused } = list("sheets.json");
    assert.deepStrictEqual(accepted.filter(refuses), []);
    assert.deepStrictEqual(
      refused.filter((css) => !refuses(css)),
      []
    );
  });

  it("renames every .this and scopes only the whole selector", () => {
    assert.strictEqual(
      sanitize(".this.this:not(.this .a) .b {}"),
      "#chat .chat__emote_container--m.chat__emote_container--m:not(.chat__emote_container--m .a) .b{}"
    );
    assert.strictEqual(
      sanitize(".a:has(+ .this)::before {}"),
      "#chat .a:has(+.chat__emote_container--m)::before{}"
    );
  });

  it("puts in assets' addresses", () => {
    assert.strictEqual(
      sanitize(
        ".this { --i: url(a.png); background: image-set('a.png' 1x), var(--j, url(a.png)) }"
      ),
      `#chat .chat__emote_container--m{--i:url(blob:a);background:image-set("blob:a"1x),var(--j,url(blob:a))}`
    );
  });

  it("names keyframes after the modifier wherever they're named", () => {
    const frames = "@KEYFRAMES a { 0% { top: 0 } } @keyframes 'b' { 0% { top: 0 } }";
    for (const [css, renamed] of [
      ["animation: a 1s", "animation:anim_chat_m--a 1s"],
      ["ANIMATION: a 1s", "animation:anim_chat_m--a 1s"],
      ["-webkit-animation: a 1s", "-webkit-animation:anim_chat_m--a 1s"],
      ["-webkit-animation-name: a, c", "-webkit-animation-name:anim_chat_m--a,c"],
      ["animation: 'b' 1s", `animation:"anim_chat_m--b"1s`],
      [
        "--n: a 1s; --o: var(--n); --p: a; animation: var(--o)",
        "--n: anim_chat_m--a 1s;--o: var(--n);--p: a;animation:var(--o)",
      ],
      ["animation: var(--a, a)", "animation:var(--a,anim_chat_m--a)"],
    ]) {
      const [first, second, rule] = sanitizeStyleSheet(
        `${frames} .this { ${css} }`,
        "chat",
        "m",
        uris
      );
      assert.strictEqual(first, "@keyframes anim_chat_m--a{0%{top:0}}");
      assert.strictEqual(second, `@keyframes "anim_chat_m--b"{0%{top:0}}`);
      assert.strictEqual(
        rule.replace(/(--[nop]:)\s*/g, "$1 "),
        `#chat .chat__emote_container--m{${renamed}}`
      );
    }
  });
});
