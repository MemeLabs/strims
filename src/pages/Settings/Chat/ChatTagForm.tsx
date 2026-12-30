// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface ChatTagFormData {
  name: string;
  color: string;
  sensitive: boolean;
}

export interface ChatTagFormProps {
  onSubmit: (data: ChatTagFormData) => void;
  error: Error;
  loading: boolean;
  values?: ChatTagFormData;
  submitLabel: string;
}

const ChatTagForm: React.FC<ChatTagFormProps> = ({
  onSubmit,
  error,
  loading,
  values = {},
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control } = useForm<ChatTagFormData>({
    mode: "onBlur",
    defaultValues: values,
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.tags.saveError")} />}
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("common.nameRequired"),
          },
        }}
        name="name"
        label={t("settings.form.name")}
        placeholder={t("settings.tags.namePlaceholder")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.tags.colorRequired"),
          },
        }}
        name="color"
        label={t("settings.tags.color")}
        placeholder={t("settings.tags.colorPlaceholder")}
      />
      <ToggleInput control={control} name="sensitive" label={t("settings.tags.sensitive")} />
      <ButtonSet>
        <Button disabled={loading}>{submitLabel}</Button>
      </ButtonSet>
    </form>
  );
};

export default ChatTagForm;
