// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";

import { Modifier } from "../../apis/strims/chat/v1/chat.pb";
import { ImageType } from "../../apis/strims/type/image.pb";
import { stillModifier } from "./stillImages";

const text = (s: string) => new TextEncoder().encode(s);

const modifier = (data: Uint8Array, name = "m") =>
  new Modifier({
    name,
    styleSheet: {
      css: "",
      assets: [{ name: "a", image: { type: ImageType.IMAGE_TYPE_GIF, data } }],
    },
  });

const shown = (m: Modifier) => m.styleSheet.assets[0].image.data;

describe("stillImages", () => {
  it("leaves a modifier alone that has nothing to stop", () => {
    assert.strictEqual(stillModifier(new Modifier({ name: "m" })), null);
    assert.strictEqual(stillModifier(modifier(text("still"))), null);
  });

  it("shows nothing until a file's first frame is there, and then at once", async () => {
    // There are no canvases here, so it's kept as it is.
    const file = text("GIF89a");
    const first = stillModifier(modifier(file));
    assert.strictEqual(shown(first.waiting).length, 0);
    assert.strictEqual(shown(await first.ready).length, file.length);

    // As each bundle makes an emote's own CSS a modifier again.
    const again = stillModifier(modifier(file, "again"));
    assert.strictEqual(again.ready, null);
    assert.strictEqual(shown(again.waiting).length, file.length);
    assert.strictEqual(again.waiting.name, "again");
  });
});
