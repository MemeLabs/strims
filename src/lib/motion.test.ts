// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";
import { readFileSync } from "fs";

import { UIConfig_AnimateEmotes as Animate } from "../apis/strims/chat/v1/chat.pb";
import { areEmotesAnimated, isAnimatedImage } from "./motion";

describe("motion", () => {
  it("follows the system only if told to", () => {
    const states = [
      Animate.ANIMATE_EMOTES_SYSTEM,
      Animate.ANIMATE_EMOTES_ALWAYS,
      Animate.ANIMATE_EMOTES_NEVER,
    ];
    assert.deepEqual(
      states.map((s) => [areEmotesAnimated(s, false), areEmotesAnimated(s, true)]),
      [
        [true, false],
        [true, true],
        [false, false],
      ]
    );
  });

  it("tells which files play by themselves", () => {
    const file = (name: string) =>
      isAnimatedImage(new Uint8Array(readFileSync(`assets/chat/modifiers/${name}`)));
    assert.deepEqual(["rain.png", "rain-static.png", "jam.svg"].map(file), [true, false, false]);

    const bytes = (s: string) => Uint8Array.from(s, (c) => c.charCodeAt(0));
    assert.equal(isAnimatedImage(bytes("GIF89a")), true);
    assert.equal(isAnimatedImage(bytes("RIFF\0\0\0\0WEBPVP8X\n\0\0\0\x02")), true);
    assert.equal(isAnimatedImage(bytes("RIFF\0\0\0\0WEBPVP8X\n\0\0\0\x10")), false);
    assert.equal(isAnimatedImage(bytes("RIFF\0\0\0\0WEBPVP8 ")), false);
    for (const cut of ["", "\x89PNG", "\x89PNG\r\n\x1a\n\0\0"]) {
      assert.equal(isAnimatedImage(bytes(cut)), false);
    }
  });
});
