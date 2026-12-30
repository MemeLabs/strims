// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { EmoteEffect_EffectCase } from "../../../apis/strims/chat/v1/chat.pb";
import { InputError } from "../../../components/Form";
import { toStyleSheetFormValue } from "../../../components/Settings/ChatStyleSheet";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ChatEmoteForm, { ChatEmoteFormData } from "./ChatEmoteForm";
import { fileTypeToMimeType, scaleToDOMScale, toEmoteProps } from "./utils";

const ChatEmoteEditFormPage: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId, emoteId } = useParams<"serverId" | "emoteId">();
  const [{ value, ...getRes }] = useCall("chatServer", "getEmote", {
    args: [{ id: BigInt(emoteId) }],
  });

  const navigate = useNavigate();
  const [updateRes, updateChatEmote] = useLazyCall("chatServer", "updateEmote", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}/emotes`),
  });

  const onSubmit = async (data: ChatEmoteFormData) => {
    const props = await toEmoteProps(data);
    try {
      await updateChatEmote({ serverId: BigInt(serverId), id: BigInt(emoteId), ...props });
    } catch {
      // The form shows updateRes.error.
    }
  };

  if (getRes.loading) {
    return null;
  }

  if (getRes.error) {
    return (
      <>
        <TableTitleBar
          label={t("settings.emotes.edit")}
          backLink={`/settings/chat-servers/${serverId}/emotes`}
        />
        <InputError error={formatError(getRes.error) || t("settings.emotes.loadError")} />
      </>
    );
  }

  const { emote } = value;
  const data: ChatEmoteFormData = {
    name: emote.name,
    image: {
      data: Base64.fromUint8Array(emote.images[0].data),
      type: fileTypeToMimeType(emote.images[0].fileType),
      height: emote.images[0].height,
      width: emote.images[0].width,
    },
    scale: {
      value: emote.images[0].scale,
      label: scaleToDOMScale(emote.images[0].scale),
    },
    contributor: emote.contributor?.name,
    contributorLink: emote.contributor?.link,
    labels: emote.labels.map((label) => ({ label, value: label })),
    enable: emote.enable,
    assetCount: 0,
    scss: "",
    extraWrapCount: 0,
    wrapAdjacent: false,
    animated: false,
    animationFrameCount: 0,
    animationDuration: 0,
    animationIterationCount: 0,
    animationEndOnFrame: 0,
    animationLoopForever: false,
    animationAlternateDirection: false,
    defaultModifiers: [],
  };

  emote.effects.forEach(({ effect }) => {
    switch (effect.case) {
      case EmoteEffect_EffectCase.CUSTOM_CSS:
        Object.assign(data, toStyleSheetFormValue(effect.customCss.styleSheet));
        data.extraWrapCount = effect.customCss.extraWrapCount;
        data.wrapAdjacent = effect.customCss.wrapAdjacent;
        break;
      case EmoteEffect_EffectCase.SPRITE_ANIMATION:
        data.animated = true;
        data.animationFrameCount = effect.spriteAnimation.frameCount;
        data.animationDuration = effect.spriteAnimation.durationMs;
        data.animationIterationCount = effect.spriteAnimation.iterationCount;
        data.animationEndOnFrame = effect.spriteAnimation.endOnFrame;
        data.animationLoopForever = effect.spriteAnimation.loopForever;
        data.animationAlternateDirection = effect.spriteAnimation.alternateDirection;
        break;
      case EmoteEffect_EffectCase.DEFAULT_MODIFIERS:
        data.defaultModifiers = effect.defaultModifiers.modifiers.map((m) => ({
          label: m,
          value: m,
        }));
        break;
    }
  });

  return (
    <>
      <TableTitleBar
        label={t("settings.emotes.edit")}
        backLink={`/settings/chat-servers/${serverId}/emotes`}
      />
      <ChatEmoteForm
        onSubmit={onSubmit}
        error={getRes.error || updateRes.error}
        loading={getRes.loading || updateRes.loading}
        values={data}
        serverId={BigInt(serverId)}
        submitLabel={t("settings.emotes.update")}
      />
    </>
  );
};

export default ChatEmoteEditFormPage;
