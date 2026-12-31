// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { useMemo, useState } from "react";

import { Emote, EmoteFileType, Modifier } from "../../apis/strims/chat/v1/chat.pb";
import { ImageType } from "../../apis/strims/type/image.pb";
import { toFileType } from "../../lib/image";
import { firstFrame, isAnimatedImage } from "../../lib/motion";

interface Still<T> {
  // Shows nothing where an image would play, in the room it takes.
  waiting: T;
  // None if that is all of it.
  ready: Promise<T> | null;
}

// The first frames of the files seen, which later bundles' emotes share.
const frozen = new WeakMap<Uint8Array, Uint8Array>();

// One that can't be read plays on, sooner than not showing at all.
const freeze = async (data: Uint8Array, type: string): Promise<Uint8Array> => {
  if (!frozen.has(data)) {
    const still = isAnimatedImage(data) ? await firstFrame(data, type).catch(() => data) : data;
    frozen.set(data, still);
  }
  return frozen.get(data);
};

const nothing = new Uint8Array();
const isReady = (data: Uint8Array) => frozen.has(data) || !isAnimatedImage(data);
const readyOrNothing = (data: Uint8Array) =>
  frozen.get(data) ?? (isAnimatedImage(data) ? nothing : data);

const stillEmote = (e: Emote): Still<Emote> | null => {
  if (!e.images.some(({ data }) => isAnimatedImage(data))) {
    return null;
  }
  const withData = (data: Uint8Array[]): Emote => ({
    ...e,
    images: e.images.map((image, i) => ({
      ...image,
      data: data[i],
      fileType: data[i] === image.data ? image.fileType : EmoteFileType.FILE_TYPE_PNG,
    })),
  });
  const type = (t: EmoteFileType) =>
    t === EmoteFileType.FILE_TYPE_GIF ? "image/gif" : "image/png";
  return {
    waiting: withData(e.images.map(({ data }) => readyOrNothing(data))),
    ready: e.images.every(({ data }) => isReady(data))
      ? null
      : Promise.all(e.images.map((i) => freeze(i.data, type(i.fileType)))).then(withData),
  };
};

/** A modifier with no image that plays by itself, or none if it has none. */
export const stillModifier = (m: Modifier): Still<Modifier> | null => {
  const assets = (m.styleSheet?.assets ?? []).filter(({ image }) => image);
  if (!assets.some(({ image }) => isAnimatedImage(image.data))) {
    return null;
  }
  const withData = (data: Uint8Array[]): Modifier => ({
    ...m,
    styleSheet: {
      ...m.styleSheet,
      assets: assets.map((asset, i) => ({
        ...asset,
        image: {
          ...asset.image,
          data: data[i],
          type: data[i] === asset.image.data ? asset.image.type : ImageType.IMAGE_TYPE_PNG,
        },
      })),
    },
  });
  return {
    waiting: withData(assets.map(({ image }) => readyOrNothing(image.data))),
    ready: assets.every(({ image }) => isReady(image.data))
      ? null
      : Promise.all(assets.map(({ image }) => freeze(image.data, toFileType(image.type)))).then(
          withData
        ),
  };
};

const useStills = <T extends object>(
  items: T[],
  isStill: boolean,
  toStill: (item: T) => Still<T> | null
): T[] => {
  const [stills] = useState(() => new WeakMap<T, T>());
  const [version, setVersion] = useState(0);

  const shown = useMemo(() => {
    if (!isStill) {
      return items;
    }
    return items.map((item) => {
      if (!stills.has(item)) {
        const still = toStill(item);
        stills.set(item, still?.waiting ?? item);
        void still?.ready?.then((ready) => {
          stills.set(item, ready);
          setVersion((v) => v + 1);
        });
      }
      return stills.get(item);
    });
  }, [items, isStill, version]);

  return shown;
};

/** The emotes, with no image that plays by itself if `isStill`. */
export const useStillEmotes = (emotes: Emote[], isStill: boolean): Emote[] =>
  useStills(emotes, isStill, stillEmote);

/** The modifiers, with no image that plays by itself if `isStill`. */
export const useStillModifiers = (modifiers: Modifier[], isStill: boolean): Modifier[] =>
  useStills(modifiers, isStill, stillModifier);
