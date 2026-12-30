// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useTitle } from "react-use";

import { Config } from "../../../apis/strims/debug/v1/debug.pb";
import {
  Button,
  ButtonSet,
  InputError,
  NetworkSelectInput,
  ToggleInput,
} from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ForwardLink from "../ForwardLink";

interface DebugConfigFormData {
  enableMockStreams: boolean;
  mockStreamNetworkKey: string;
}

const DebugConfigForm = () => {
  const { t } = useTranslation();
  useTitle(t("settings.debug.title"));

  const [setConfigRes, setConfig] = useLazyCall("debug", "setConfig");

  const { handleSubmit, reset, control, formState } = useForm<DebugConfigFormData>({
    mode: "onBlur",
    defaultValues: {
      enableMockStreams: false,
    },
  });

  const setValues = ({ config }: { config?: Config }) =>
    reset(
      {
        enableMockStreams: config.enableMockStreams,
        mockStreamNetworkKey: Base64.fromUint8Array(config.mockStreamNetworkKey),
      },
      {
        keepDirty: false,
        keepIsValid: false,
      }
    );

  useCall("debug", "getConfig", { onComplete: (res) => setValues(res) });

  const onSubmit = handleSubmit(async (data) => {
    try {
      const res = await setConfig({
        config: {
          enableMockStreams: data.enableMockStreams,
          mockStreamNetworkKey: Base64.toUint8Array(data.mockStreamNetworkKey),
        },
      });
      setValues(res);
    } catch {
      // The form shows setConfigRes.error.
    }
  });

  return (
    <>
      <TableTitleBar label={t("settings.debug.heading")} />
      <form className="thing_form" onSubmit={onSubmit}>
        {setConfigRes.error && (
          <InputError error={formatError(setConfigRes.error) || t("settings.form.saveError")} />
        )}
        <ToggleInput
          control={control}
          label={t("settings.debug.enableMockStreams")}
          name="enableMockStreams"
        />
        <NetworkSelectInput
          control={control}
          allowEmpty
          name="mockStreamNetworkKey"
          label={t("settings.debug.mockStreamNetwork")}
          placeholder={t("settings.form.networkPlaceholder")}
        />
        <ButtonSet>
          <Button disabled={formState.isSubmitting || !formState.isDirty}>
            {t("settings.form.save")}
          </Button>
        </ButtonSet>
        <ForwardLink to={`/settings/debug/mock-stream`} title={t("settings.debug.mockStreams")} />
      </form>
    </>
  );
};

export default DebugConfigForm;
