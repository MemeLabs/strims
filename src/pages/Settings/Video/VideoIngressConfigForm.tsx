// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useTitle } from "react-use";

import { VideoIngressConfig } from "../../../apis/strims/video/v1/ingress.pb";
import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { isAddrLength, isHostOptionalPort, isHostPort } from "../../../lib/address";
import { formatError } from "../../../lib/rpcError";
import ForwardLink from "../ForwardLink";

interface VideoIngressConfigFormData {
  enabled: boolean;
  serverAddr: string;
  publicServerAddr: string;
  serviceNetworkKeys: string[];
}

const VideoIngressConfigForm = () => {
  const { t } = useTranslation();
  useTitle(t("settings.videoIngress.title"));

  const [setConfigRes, setConfig] = useLazyCall("videoIngress", "setConfig");

  const { handleSubmit, reset, control, formState } = useForm<VideoIngressConfigFormData>({
    mode: "onBlur",
    defaultValues: {
      enabled: false,
      serverAddr: "",
      publicServerAddr: "",
      serviceNetworkKeys: [],
    },
  });

  const setValues = ({ config }: { config?: VideoIngressConfig }) =>
    reset(
      {
        enabled: config.enabled,
        serverAddr: config.serverAddr,
        publicServerAddr: config.publicServerAddr,
        serviceNetworkKeys: config.serviceNetworkKeys?.map((value) => Base64.fromUint8Array(value)),
      },
      {
        keepDirty: false,
        keepIsValid: false,
      }
    );

  useCall("videoIngress", "getConfig", { onComplete: (res) => setValues(res) });

  const onSubmit = handleSubmit(async (data) => {
    try {
      const res = await setConfig({
        config: {
          enabled: data.enabled,
          serverAddr: data.serverAddr,
          publicServerAddr: data.publicServerAddr,
          serviceNetworkKeys: data.serviceNetworkKeys?.map((value) => Base64.toUint8Array(value)),
        },
      });
      setValues(res);
    } catch {
      // The form shows setConfigRes.error.
    }
  });

  return (
    <>
      <TableTitleBar label={t("settings.videoIngress.heading")} />
      <form className="thing_form" onSubmit={onSubmit}>
        {setConfigRes.error && (
          <InputError error={formatError(setConfigRes.error) || t("settings.form.saveError")} />
        )}
        <ToggleInput control={control} label={t("settings.form.enable")} name="enabled" />
        <TextInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("settings.videoIngress.serverRequired"),
            },
            validate: {
              length: (v: string) => isAddrLength(v) || t("settings.videoIngress.serverTooLong"),
              hostPort: (v: string) => isHostPort(v) || t("settings.videoIngress.serverInvalid"),
            },
          }}
          label={t("settings.videoIngress.server")}
          description={t("settings.videoIngress.serverDescription")}
          name="serverAddr"
          placeholder={t("settings.videoIngress.serverPlaceholder")}
        />
        <TextInput
          control={control}
          rules={{
            validate: {
              length: (v: string) => isAddrLength(v) || t("settings.videoIngress.publicTooLong"),
              host: (v: string) =>
                !v || isHostOptionalPort(v) || t("settings.videoIngress.publicInvalid"),
            },
          }}
          label={t("settings.videoIngress.public")}
          description={t("settings.videoIngress.publicDescription")}
          name="publicServerAddr"
          placeholder={t("settings.videoIngress.publicPlaceholder")}
        />
        {/*
          The sharing field (serviceNetworkKeys) is hidden: no node serves
          VideoIngressShare, so networks picked there would let no peer
          create streams. The form saves the stored keys as it loaded them.
        */}
        <ButtonSet>
          <Button disabled={formState.isSubmitting || !formState.isDirty}>
            {t("settings.form.save")}
          </Button>
        </ButtonSet>
        <ForwardLink to="/settings/video/channels" title={t("settings.videoChannel.heading")} />
      </form>
    </>
  );
};

export default VideoIngressConfigForm;
