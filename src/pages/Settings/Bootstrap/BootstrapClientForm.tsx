// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { SubmitHandler, useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import createUrlRegExp from "url-regex-safe";

import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface BootstrapFormData {
  url: string;
  insecureSkipVerifyTls: boolean;
}

export interface BootstrapFormProps {
  values?: BootstrapFormData;
  onSubmit: SubmitHandler<BootstrapFormData>;
  error: Error;
  loading: boolean;
  submitLabel: string;
}

const BootstrapForm: React.FC<BootstrapFormProps> = ({
  values,
  onSubmit,
  error,
  loading,
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control } = useForm<BootstrapFormData>({
    mode: "onBlur",
    defaultValues: {
      url: "",
      ...values,
    },
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.bootstrap.saveError")} />}
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.form.urlRequired"),
          },
          pattern: {
            value: createUrlRegExp(),
            message: t("settings.bootstrap.urlInvalid"),
          },
        }}
        autoCapitalize="off"
        autoCorrect="off"
        label={t("settings.form.url")}
        name="url"
        placeholder={t("settings.bootstrap.urlPlaceholder")}
      />
      <ToggleInput
        control={control}
        name="insecureSkipVerifyTls"
        label={t("settings.bootstrap.insecure")}
        description={t("settings.bootstrap.insecureDescription")}
      />
      <ButtonSet>
        <Button disabled={loading}>{submitLabel}</Button>
      </ButtonSet>
    </form>
  );
};

export default BootstrapForm;
