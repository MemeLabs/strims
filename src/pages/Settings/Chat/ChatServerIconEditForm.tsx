// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { ImageValue, InputError } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { fromFormImageValue, toFormImageValue } from "../../../lib/image";
import { formatError } from "../../../lib/rpcError";
import ChatServerIconForm, { ChatServerIconFormData } from "./ChatServerIconForm";

export interface ChatServerIconEditFormData {
  image: ImageValue;
}

const ChatServerIconEditForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ value, ...getRes }] = useCall("chatServer", "getServerIcon", {
    args: [{ serverId: BigInt(serverId) }],
  });
  const navigate = useNavigate();
  const [updateRes, updateServerIcon] = useLazyCall("chatServer", "updateServerIcon", {
    onComplete: () => navigate(`/settings/chat-servers/${serverId}`),
  });

  const onSubmit = async (data: ChatServerIconFormData) => {
    try {
      await updateServerIcon({
        serverId: BigInt(serverId),
        image: fromFormImageValue(data.image),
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
          label={t("settings.chat.editIcon")}
          backLink={`/settings/chat-servers/${serverId}`}
        />
        <InputError error={formatError(getRes.error) || t("settings.chat.iconLoadError")} />
      </>
    );
  }

  const data: ChatServerIconFormData = {
    image: value.serverIcon ? toFormImageValue(value.serverIcon.image) : null,
  };

  return (
    <>
      <TableTitleBar
        label={t("settings.chat.editIcon")}
        backLink={`/settings/chat-servers/${serverId}`}
      />
      <ChatServerIconForm
        onSubmit={onSubmit}
        error={getRes.error || updateRes.error}
        loading={getRes.loading || updateRes.loading}
        values={data}
        submitLabel={t("settings.chat.updateIcon")}
      />
    </>
  );
};

export default ChatServerIconEditForm;
