// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { useTitle } from "react-use";

import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { toImageType } from "../../../lib/image";
import VideoChannelForm, { VideoChannelFormData } from "./VideoChannelForm";

const ChatModifierCreateFormPage: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.videoChannel.title"));

  const [{ value }] = useCall("videoChannel", "list");
  const navigate = useNavigate();
  const [{ error, loading }, createChannel] = useLazyCall("videoChannel", "create", {
    onComplete: () => navigate(`/settings/video/channels`, { replace: true }),
  });

  const onSubmit = React.useCallback(async (data: VideoChannelFormData) => {
    try {
      await createChannel({
        directoryListingSnippet: {
          channelName: data.channelName,
          channelLogo: {
            sourceOneof: {
              image: {
                data: Base64.toUint8Array(data.channelLogo.data),
                type: toImageType(data.channelLogo.type),
                height: data.channelLogo.height,
                width: data.channelLogo.width,
              },
            },
          },
          title: data.title,
          description: data.description,
          tags: data.tags.map(({ value }) => value),
          themeColor: data.themeColor?.value,
        },
        networkKey: Base64.toUint8Array(data.networkKey),
      });
    } catch {
      // The form shows error.
    }
  }, []);

  const backLink = value?.channels.length ? `/settings/video/channels` : `/settings/video/ingress`;

  return (
    <>
      <TableTitleBar label={t("settings.videoChannel.create")} backLink={backLink} />
      <VideoChannelForm
        onSubmit={onSubmit}
        error={error}
        loading={loading}
        submitLabel={t("settings.videoChannel.create")}
      />
    </>
  );
};

export default ChatModifierCreateFormPage;
