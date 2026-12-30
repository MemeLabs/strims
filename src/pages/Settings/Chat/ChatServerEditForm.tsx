// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { InputError } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ChatServerForm, { ChatServerFormData } from "./ChatServerForm";

const ChatServerEditForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ value, ...getRes }] = useCall("chatServer", "getServer", {
    args: [{ id: BigInt(serverId) }],
  });

  const navigate = useNavigate();
  const [updateRes, updateChatServer] = useLazyCall("chatServer", "updateServer", {
    onComplete: () => navigate("/settings/chat-servers"),
  });

  const onSubmit = async (data: ChatServerFormData) => {
    try {
      await updateChatServer({
        id: BigInt(serverId),
        networkKey: Base64.toUint8Array(data.networkKey),
        room: {
          name: data.name,
        },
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
        <TableTitleBar label={t("settings.chat.edit")} backLink="/settings/chat-servers" />
        <InputError error={formatError(getRes.error) || t("settings.chat.loadError")} />
      </>
    );
  }

  const { server } = value;
  const data: ChatServerFormData = {
    name: server.room.name,
    networkKey: Base64.fromUint8Array(server.networkKey),
  };

  return (
    <>
      <TableTitleBar label={t("settings.chat.edit")} backLink="/settings/chat-servers" />
      <ChatServerForm
        onSubmit={onSubmit}
        error={getRes.error || updateRes.error}
        loading={getRes.loading || updateRes.loading}
        id={BigInt(serverId)}
        values={data}
        submitLabel={t("settings.chat.update")}
      />
    </>
  );
};

export default ChatServerEditForm;
