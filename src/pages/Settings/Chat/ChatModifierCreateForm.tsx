// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { fromStyleSheetFormValue } from "../../../components/Settings/ChatStyleSheet";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import ChatModifierForm, { ChatModifierFormData } from "./ChatModifierForm";

const ChatModifierCreateFormPage: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ value }] = useCall("chatServer", "listModifiers", {
    args: [{ serverId: BigInt(serverId) }],
  });
  const navigate = useNavigate();
  const [{ error, loading }, createChatModifier] = useLazyCall("chatServer", "createModifier", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}/modifiers`, { replace: true }),
  });

  const onSubmit = async (data: ChatModifierFormData) => {
    const styleSheet = await fromStyleSheetFormValue(data);
    try {
      await createChatModifier({ serverId: BigInt(serverId), ...data, styleSheet });
    } catch {
      // The form shows error.
    }
  };

  const backLink = value?.modifiers.length
    ? `/settings/chat-servers/${serverId}/modifiers`
    : `/settings/chat-servers/${serverId}`;

  return (
    <>
      <TableTitleBar label={t("settings.modifiers.create")} backLink={backLink} />
      <ChatModifierForm
        onSubmit={onSubmit}
        error={error}
        loading={loading}
        submitLabel={t("settings.modifiers.create")}
      />
    </>
  );
};

export default ChatModifierCreateFormPage;
