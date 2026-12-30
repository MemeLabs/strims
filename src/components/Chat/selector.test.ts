// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";
import { readFileSync } from "fs";
import { join } from "path";

import * as csstree from "css-tree";

import { sanitizeSelector } from "./selector";

const sanitize = (css: string) => {
  const selector = csstree.parse(css, { context: "selector" }) as csstree.Selector;
  return sanitizeSelector(selector, "chat", "m") ? csstree.generate(selector) : null;
};

describe("sanitizeSelector", () => {
  const list = JSON.parse(
    readFileSync(join(__dirname, "../../../crates/strims-emote/tests/data/selectors.json"), "utf8")
  ) as { accepted: string[]; refused: string[] };

  it("accepts and refuses what the native renderer does", () => {
    assert.deepStrictEqual(
      list.accepted.filter((css) => sanitize(css) === null),
      []
    );
    assert.deepStrictEqual(
      list.refused.filter((css) => sanitize(css) !== null),
      []
    );
  });

  it("renames every .this and scopes only the whole selector", () => {
    assert.strictEqual(
      sanitize(".this.this:not(.this .a) .b"),
      "#chat .chat__emote_container--m.chat__emote_container--m:not(.chat__emote_container--m .a) .b"
    );
    assert.strictEqual(
      sanitize(".a:has(+ .this)::before"),
      "#chat .a:has(+.chat__emote_container--m)::before"
    );
  });
});
