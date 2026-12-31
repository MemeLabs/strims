// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { UIConfig_AnimateEmotes } from "../apis/strims/chat/v1/chat.pb";

export const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";

/** Whether emotes move, given whether the system asks for less motion. */
export const areEmotesAnimated = (setting: UIConfig_AnimateEmotes, isReduced: boolean): boolean => {
  switch (setting) {
    case UIConfig_AnimateEmotes.ANIMATE_EMOTES_ALWAYS:
      return true;
    case UIConfig_AnimateEmotes.ANIMATE_EMOTES_NEVER:
      return false;
    default:
      return !isReduced;
  }
};

const text = (data: Uint8Array, start: number, end: number) =>
  String.fromCharCode(...data.subarray(start, end));

// Whether a PNG has an animation control chunk, which comes before its data.
const isAnimatedPNG = (data: Uint8Array): boolean => {
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  for (let i = 8; i + 8 <= data.length; i += view.getUint32(i) + 12) {
    const type = text(data, i + 4, i + 8);
    if (type === "acTL" || type === "IDAT") {
      return type === "acTL";
    }
  }
  return false;
};

/** Whether an image file may play by itself, which CSS can't stop. */
export const isAnimatedImage = (data: Uint8Array): boolean => {
  if (text(data, 0, 4) === "GIF8") {
    return true;
  }
  if (text(data, 1, 4) === "PNG") {
    return isAnimatedPNG(data);
  }
  if (text(data, 0, 4) === "RIFF" && text(data, 8, 16) === "WEBPVP8X") {
    return (data[20] & 2) !== 0;
  }
  return text(data, 4, 12) === "ftypavis";
};

/** An image file's first frame, as a PNG. */
export const firstFrame = async (data: Uint8Array, type: string): Promise<Uint8Array> => {
  const blob = new Blob([data as Uint8Array<ArrayBuffer>], { type });
  const image = await createImageBitmap(blob);
  const canvas = document.createElement("canvas");
  canvas.width = image.width;
  canvas.height = image.height;
  canvas.getContext("2d").drawImage(image, 0, 0);
  image.close();
  const still = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (still === null) {
    throw new Error("the image has no first frame");
  }
  return new Uint8Array(await still.arrayBuffer());
};
