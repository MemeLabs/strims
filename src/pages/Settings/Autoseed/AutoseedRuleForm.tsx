// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { SubmitHandler, useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import {
  Button,
  ButtonSet,
  InputError,
  NetworkSelectInput,
  TextInput,
} from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface AutoseedRuleFormData {
  label: string;
  networkKey: string;
  swarmId: string;
  salt: string;
}

export interface AutoseedRuleFormProps {
  values?: AutoseedRuleFormData;
  onSubmit: SubmitHandler<AutoseedRuleFormData>;
  error: Error;
  loading: boolean;
  submitLabel: string;
}

const AutoseedRuleForm: React.FC<AutoseedRuleFormProps> = ({
  values,
  onSubmit,
  error,
  loading,
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control, formState } = useForm<AutoseedRuleFormData>({
    mode: "onBlur",
    defaultValues: {
      label: "",
      networkKey: "",
      swarmId: "",
      salt: "",
      ...values,
    },
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.autoseed.saveError")} />}
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.form.labelRequired"),
          },
        }}
        label={t("settings.form.label")}
        placeholder={t("settings.form.label")}
        name="label"
      />
      <NetworkSelectInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.form.networkRequired"),
          },
        }}
        name="networkKey"
        label={t("settings.form.network")}
        placeholder={t("settings.form.networkPlaceholder")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.autoseed.swarmIdRequired"),
          },
          // What the pages' base32Decode (RFC 4648) reads.
          pattern: {
            value: /^[A-Z2-7]+=*$/,
            message: t("settings.autoseed.swarmIdInvalid"),
          },
        }}
        label={t("settings.autoseed.swarmId")}
        placeholder={t("settings.autoseed.swarmId")}
        name="swarmId"
      />
      <TextInput
        control={control}
        label={t("settings.autoseed.salt")}
        placeholder={t("settings.autoseed.salt")}
        name="salt"
      />
      <ButtonSet>
        <Button disabled={loading || formState.isSubmitting || !formState.isDirty}>
          {submitLabel}
        </Button>
      </ButtonSet>
    </form>
  );
};

export default AutoseedRuleForm;
