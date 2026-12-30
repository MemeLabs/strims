// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { useTitle } from "react-use";

import { Button, ButtonSet, InputError, TextInput } from "../../../components/Form";
import { TableTitleBar } from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import { validNamePattern, validNetworkNamePattern } from "../../../lib/validation";

const CreateForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.network.title"));

  const navigate = useNavigate();
  const [{ value }] = useCall("network", "list");
  const [{ error, loading }, createNetwork] = useLazyCall("network", "createServer", {
    onComplete: (res) => navigate(`/settings/networks/${res.network.id}`, { replace: true }),
  });
  const { control, handleSubmit } = useForm<{
    name: string;
    alias: string;
  }>({
    mode: "onBlur",
  });

  const onSubmit = handleSubmit(async (data) => {
    try {
      await createNetwork(data);
    } catch {
      // The form shows error.
    }
  });

  return (
    <>
      <TableTitleBar
        label={t("settings.network.create")}
        backLink={!!value?.networks.length && "/settings/networks"}
      />
      <form className="thing_form" onSubmit={onSubmit}>
        {error && <InputError error={formatError(error) || t("settings.network.createError")} />}
        <TextInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("common.nameRequired"),
            },
            pattern: {
              value: validNetworkNamePattern,
              message: t("settings.network.nameInvalid"),
            },
          }}
          label={t("settings.form.name")}
          name="name"
          placeholder={t("settings.network.namePlaceholder")}
        />
        <TextInput
          control={control}
          rules={{
            pattern: {
              value: validNamePattern,
              message: t("common.nameInvalid"),
            },
          }}
          label={t("settings.network.alias")}
          name="alias"
          placeholder={t("inviteAuth.aliasPlaceholder")}
        />
        <ButtonSet>
          <Button disabled={loading}>{t("settings.network.create")}</Button>
        </ButtonSet>
      </form>
    </>
  );
};

export default CreateForm;
