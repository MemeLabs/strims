// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useTitle } from "react-use";

import { Config } from "../../../apis/strims/autoseed/v1/autoseed.pb";
import { Button, ButtonSet, InputError, ToggleInput } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ForwardLink from "../ForwardLink";

interface AutoseedConfigFormData {
  enable: boolean;
}

const AutoseedConfigForm = () => {
  const { t } = useTranslation();
  useTitle(t("settings.autoseed.title"));

  const [setConfigRes, setConfig] = useLazyCall("autoseed", "setConfig");

  const { handleSubmit, reset, control, formState } = useForm<AutoseedConfigFormData>({
    mode: "onBlur",
    defaultValues: {
      enable: false,
    },
  });

  const setValues = ({ config }: { config?: Config }) =>
    reset(
      {
        enable: config.enable,
      },
      {
        keepDirty: false,
        keepIsValid: false,
      }
    );

  useCall("autoseed", "getConfig", { onComplete: (res) => setValues(res) });

  const onSubmit = handleSubmit(async (data) => {
    try {
      const res = await setConfig({
        config: {
          enable: data.enable,
        },
      });
      setValues(res);
    } catch {
      // The form shows setConfigRes.error.
    }
  });

  return (
    <>
      <TableTitleBar label={t("settings.autoseed.heading")} />
      <form className="thing_form" onSubmit={onSubmit}>
        {setConfigRes.error && (
          <InputError error={formatError(setConfigRes.error) || t("settings.form.saveError")} />
        )}
        <ToggleInput control={control} label={t("settings.form.enable")} name="enable" />
        <ButtonSet>
          <Button disabled={formState.isSubmitting || !formState.isDirty}>
            {t("settings.form.save")}
          </Button>
        </ButtonSet>
        <ForwardLink to={`/settings/autoseed/rules`} title={t("settings.autoseed.rules")} />
      </form>
    </>
  );
};

export default AutoseedConfigForm;
