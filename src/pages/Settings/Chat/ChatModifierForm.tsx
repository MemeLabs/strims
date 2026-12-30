// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { FormProvider, useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../../../components/Form";
import {
  ChatStyleSheetFormData,
  ChatStyleSheetInput,
} from "../../../components/Settings/ChatStyleSheet";
import { formatError } from "../../../lib/rpcError";

export interface ChatModifierFormData extends ChatStyleSheetFormData {
  name: string;
  priority: number;
  internal: boolean;
  extraWrapCount: number;
  procChance: number;
}

export interface ChatModifierFormProps {
  onSubmit: (data: ChatModifierFormData) => void;
  error: Error;
  loading: boolean;
  values?: ChatModifierFormData;
  submitLabel: string;
}

const ChatModifierForm: React.FC<ChatModifierFormProps> = ({
  onSubmit,
  error,
  loading,
  values = {},
  submitLabel,
}) => {
  const { t } = useTranslation();
  const formMethods = useForm<ChatModifierFormData>({
    mode: "onBlur",
    defaultValues: values,
  });
  const { handleSubmit, control, watch } = formMethods;

  const internal = watch("internal");

  return (
    <FormProvider {...formMethods}>
      <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
        {error && <InputError error={formatError(error) || t("settings.modifiers.saveError")} />}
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
          placeholder={t("settings.modifiers.namePlaceholder")}
        />
        <TextInput
          control={control}
          type="number"
          name="priority"
          label={t("settings.modifiers.priority")}
          placeholder={t("settings.modifiers.priorityPlaceholder")}
        />
        <TextInput
          control={control}
          rules={{
            min: 0,
            max: {
              value: 10,
              message: t("settings.chatStyle.tooManyWrappers"),
            },
          }}
          type="number"
          name="extraWrapCount"
          label={t("settings.chatStyle.extraWrappers")}
          placeholder={t("settings.chatStyle.extraWrappersPlaceholder")}
        />
        <ChatStyleSheetInput />
        <ToggleInput control={control} name="internal" label={t("settings.modifiers.internal")} />
        <TextInput
          control={control}
          name="procChance"
          label={t("settings.modifiers.procChance")}
          type="number"
          placeholder={t("settings.modifiers.procChancePlaceholder")}
          disabled={!internal}
        />
        <ButtonSet>
          <Button disabled={loading}>{submitLabel}</Button>
        </ButtonSet>
      </form>
    </FormProvider>
  );
};

export default ChatModifierForm;
