// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { InputError } from "../../../components/Form";
import {
  fromStyleSheetFormValue,
  toStyleSheetFormValue,
} from "../../../components/Settings/ChatStyleSheet";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ChatModifierForm, { ChatModifierFormData } from "./ChatModifierForm";

const ChatModifierEditForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId, modifierId } = useParams<"serverId" | "modifierId">();
  const [getRes] = useCall("chatServer", "getModifier", { args: [{ id: BigInt(modifierId) }] });

  const navigate = useNavigate();
  const [updateRes, updateChatModifier] = useLazyCall("chatServer", "updateModifier", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}/modifiers`),
  });

  const onSubmit = async (data: ChatModifierFormData) => {
    const styleSheet = await fromStyleSheetFormValue(data);
    try {
      await updateChatModifier({
        id: BigInt(modifierId),
        serverId: BigInt(serverId),
        ...data,
        styleSheet,
      });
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
          label={t("settings.modifiers.edit")}
          backLink={`/settings/chat-servers/${serverId}/modifiers`}
        />
        <InputError error={formatError(getRes.error) || t("settings.modifiers.loadError")} />
      </>
    );
  }

  const { modifier } = getRes.value;
  const values = {
    ...modifier,
    ...toStyleSheetFormValue(modifier.styleSheet),
  };

  return (
    <>
      <TableTitleBar
        label={t("settings.modifiers.edit")}
        backLink={`/settings/chat-servers/${serverId}/modifiers`}
      />
      <ChatModifierForm
        onSubmit={onSubmit}
        error={getRes.error || updateRes.error}
        loading={getRes.loading || updateRes.loading}
        values={values}
        submitLabel={t("settings.modifiers.update")}
      />
    </>
  );
};

export default ChatModifierEditForm;
