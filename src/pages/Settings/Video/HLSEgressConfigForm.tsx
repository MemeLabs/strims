// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useTitle } from "react-use";

import { HLSEgressConfig } from "../../../apis/strims/video/v1/hls_egress.pb";
import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { isAddrLength, isHttpUrl } from "../../../lib/address";
import { formatError } from "../../../lib/rpcError";

interface HLSEgressConfigFormData {
  enabled: boolean;
  serverAddr: string;
  publicServerAddr: string;
  serviceNetworkKeys: string[];
}

const HLSEgressConfigForm = () => {
  const { t } = useTranslation();
  useTitle(t("settings.videoEgress.title"));

  const [setConfigRes, setConfig] = useLazyCall("hlsEgress", "setConfig");

  const { handleSubmit, reset, control, formState } = useForm<HLSEgressConfigFormData>({
    mode: "onBlur",
    defaultValues: {
      enabled: false,
      serverAddr: "",
      publicServerAddr: "",
      serviceNetworkKeys: [],
    },
  });

  const setValues = ({ config }: { config?: HLSEgressConfig }) =>
    reset(
      {
        enabled: config.enabled,
        publicServerAddr: config.publicServerAddr,
      },
      {
        keepDirty: false,
        keepIsValid: false,
      }
    );

  useCall("hlsEgress", "getConfig", { onComplete: (res) => setValues(res) });

  const onSubmit = handleSubmit(async (data) => {
    try {
      const res = await setConfig({
        config: {
          enabled: data.enabled,
          publicServerAddr: data.publicServerAddr,
        },
      });
      setValues(res);
    } catch {
      // The form shows setConfigRes.error.
    }
  });

  return (
    <>
      <TableTitleBar label={t("settings.videoEgress.heading")} />
      <form className="thing_form" onSubmit={onSubmit}>
        {setConfigRes.error && (
          <InputError error={formatError(setConfigRes.error) || t("settings.form.saveError")} />
        )}
        <ToggleInput control={control} label={t("settings.form.enable")} name="enabled" />
        <TextInput
          control={control}
          rules={{
            validate: {
              length: (v: string) => isAddrLength(v) || t("settings.videoEgress.publicTooLong"),
              url: (v: string) => !v || isHttpUrl(v) || t("settings.videoEgress.publicInvalid"),
            },
          }}
          label={t("settings.videoEgress.public")}
          description={t("settings.videoEgress.publicDescription")}
          name="publicServerAddr"
          placeholder={t("settings.videoEgress.publicPlaceholder")}
        />
        <ButtonSet>
          <Button disabled={formState.isSubmitting || !formState.isDirty}>
            {t("settings.form.save")}
          </Button>
        </ButtonSet>
      </form>
    </>
  );
};

export default HLSEgressConfigForm;
