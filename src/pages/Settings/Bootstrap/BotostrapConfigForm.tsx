// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useTitle } from "react-use";

import { Config, SetConfigResponse } from "../../../apis/strims/network/v1/bootstrap/bootstrap.pb";
import { Button, ButtonSet, InputError, ToggleInput } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import ForwardLink from "../ForwardLink";

interface BootstrapConfigFormProps {
  config: Config;
  onCreate: (res: SetConfigResponse) => void;
}

const BootstrapConfigForm = ({ onCreate, config }: BootstrapConfigFormProps) => {
  const { t } = useTranslation();
  const [{ error, loading }, setConfig] = useLazyCall("bootstrap", "setConfig", {
    onComplete: onCreate,
  });
  const { control, handleSubmit } = useForm<{
    enablePublishing: boolean;
  }>({
    mode: "onBlur",
    defaultValues: {
      enablePublishing: config.enablePublishing,
    },
  });

  const onSubmit = handleSubmit(async (data) => {
    try {
      await setConfig({
        config: {
          enablePublishing: data.enablePublishing,
        },
      });
    } catch {
      // The form shows error.
    }
  });

  return (
    <form className="thing_form" onSubmit={onSubmit}>
      {error && <InputError error={formatError(error) || t("settings.form.saveError")} />}
      <ToggleInput
        control={control}
        label={t("settings.bootstrap.publishing")}
        name="enablePublishing"
      />
      <ButtonSet>
        <Button disabled={loading}>{t("settings.form.store")}</Button>
      </ButtonSet>
      <ForwardLink to={`/settings/bootstrap/clients`} title={t("settings.bootstrap.clients")} />
    </form>
  );
};

const BootstrapConfigPage: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.bootstrap.title"));

  const [{ value, error }, getConfig] = useCall("bootstrap", "getConfig");

  return (
    <>
      <TableTitleBar label={t("settings.bootstrap.config")} />
      {error && (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.form.loadError")} />
        </div>
      )}
      {value && <BootstrapConfigForm config={value.config} onCreate={() => getConfig()} />}
    </>
  );
};

export default BootstrapConfigPage;
