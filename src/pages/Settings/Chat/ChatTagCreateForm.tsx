// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import ChatTagForm, { ChatTagFormData } from "./ChatTagForm";

const ChatTagCreateFormPage: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ value }] = useCall("chatServer", "listTags", {
    args: [{ serverId: BigInt(serverId) }],
  });
  const navigate = useNavigate();
  const [{ error, loading }, createChatTag] = useLazyCall("chatServer", "createTag", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}/tags`, { replace: true }),
  });

  const onSubmit = async (data: ChatTagFormData) => {
    try {
      await createChatTag({
        serverId: BigInt(serverId),
        ...data,
      });
    } catch {
      // The form shows error.
    }
  };

  const backLink = value?.tags.length
    ? `/settings/chat-servers/${serverId}/tags`
    : `/settings/chat-servers/${serverId}`;

  return (
    <>
      <TableTitleBar label={t("settings.tags.create")} backLink={backLink} />
      <ChatTagForm
        onSubmit={onSubmit}
        error={error}
        loading={loading}
        submitLabel={t("settings.tags.create")}
      />
    </>
  );
};

export default ChatTagCreateFormPage;
