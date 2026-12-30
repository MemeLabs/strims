// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React, { useEffect } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface NetworkDirectoryFormData {
  angelthumpEnable: boolean;
  twitchEnable: boolean;
  twitchClientId: string;
  twitchClientSecret: string;
  youtubeEnable: boolean;
  youtubePublicApiKey: string;
  swarmEnable: boolean;
}

export interface NetworkDirectoryFormProps {
  onSubmit: (data: NetworkDirectoryFormData) => void;
  error: Error;
  loading: boolean;
  values?: NetworkDirectoryFormData;
}

const NetworkDirectoryForm: React.FC<NetworkDirectoryFormProps> = ({
  onSubmit,
  error,
  loading,
  values = {},
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control, watch, clearErrors } = useForm<NetworkDirectoryFormData>({
    mode: "onBlur",
    defaultValues: values,
  });

  const { twitchEnable, youtubeEnable } = watch();
  useEffect(() => clearErrors(["twitchClientId", "twitchClientSecret"]), [twitchEnable]);
  useEffect(() => clearErrors(["youtubePublicApiKey"]), [youtubeEnable]);

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.network.updateError")} />}
      <ToggleInput
        control={control}
        name="angelthumpEnable"
        label={t("settings.network.allowAngelThump")}
      />
      <ToggleInput
        control={control}
        name="twitchEnable"
        label={t("settings.network.allowTwitch")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: twitchEnable,
            message: t("settings.network.twitchIdRequired"),
          },
        }}
        name="twitchClientId"
        autoComplete="off"
        label={t("settings.network.twitchId")}
        placeholder={t("settings.network.twitchIdPlaceholder")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: twitchEnable,
            message: t("settings.network.twitchSecretRequired"),
          },
        }}
        name="twitchClientSecret"
        autoComplete="off"
        type="password"
        label={t("settings.network.twitchSecret")}
        placeholder={t("settings.network.twitchSecretPlaceholder")}
      />
      <ToggleInput
        control={control}
        name="youtubeEnable"
        label={t("settings.network.allowYouTube")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: youtubeEnable,
            message: t("settings.network.youTubeKeyRequired"),
          },
        }}
        name="youtubePublicApiKey"
        autoComplete="off"
        type="password"
        label={t("settings.network.youTubeKey")}
        placeholder={t("settings.network.youTubeKeyPlaceholder")}
      />
      <ToggleInput control={control} name="swarmEnable" label={t("settings.network.allowSwarm")} />
      <ButtonSet>
        <Button disabled={loading}>
          {values ? t("settings.network.update") : t("settings.network.create")}
        </Button>
      </ButtonSet>
    </form>
  );
};

export default NetworkDirectoryForm;
