// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import ChatTagForm, { ChatTagFormData } from "./ChatTagForm";

const ChatTagEditForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId, tagId } = useParams<"serverId" | "tagId">();
  const [getRes] = useCall("chatServer", "getTag", { args: [{ id: BigInt(tagId) }] });

  const navigate = useNavigate();
  const [updateRes, updateChatTag] = useLazyCall("chatServer", "updateTag", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}`),
  });

  const onSubmit = async (data: ChatTagFormData) => {
    try {
      await updateChatTag({
        id: BigInt(tagId),
        serverId: BigInt(serverId),
        ...data,
      });
    } catch {
      // The form shows updateRes.error.
    }
  };

  if (getRes.loading) {
    return null;
  }

  return (
    <>
      <TableTitleBar
        label={t("settings.tags.edit")}
        backLink={`/settings/chat-servers/${serverId}/tags`}
      />
      <ChatTagForm
        onSubmit={onSubmit}
        error={getRes.error || updateRes.error}
        loading={getRes.loading || updateRes.loading}
        values={getRes.value?.tag}
        submitLabel={t("settings.tags.update")}
      />
    </>
  );
};

export default ChatTagEditForm;
