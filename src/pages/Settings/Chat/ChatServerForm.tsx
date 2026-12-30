// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import {
  Button,
  ButtonSet,
  InputError,
  NetworkSelectInput,
  TextInput,
} from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";
import ForwardLink from "../ForwardLink";

export interface ChatServerFormData {
  name: string;
  networkKey: string;
}

export interface ChatServerFormProps {
  onSubmit: (data: ChatServerFormData) => void;
  error: Error;
  loading: boolean;
  id?: bigint;
  values?: ChatServerFormData;
  submitLabel: string;
}

const ChatServerForm: React.FC<ChatServerFormProps> = ({
  onSubmit,
  error,
  loading,
  id,
  values,
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control, formState } = useForm<ChatServerFormData>({
    mode: "onBlur",
    defaultValues: values,
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.chat.saveError")} />}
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
        placeholder={t("settings.chat.namePlaceholder")}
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
      <ButtonSet>
        <Button disabled={loading || formState.isSubmitting || !formState.isDirty}>
          {submitLabel}
        </Button>
      </ButtonSet>
      {!!id && (
        <>
          <ForwardLink to={`/settings/chat-servers/${id}/icon`} title={t("settings.chat.icon")} />
          <ForwardLink
            to={`/settings/chat-servers/${id}/emotes`}
            title={t("settings.emotes.heading")}
          />
          <ForwardLink
            to={`/settings/chat-servers/${id}/modifiers`}
            title={t("settings.modifiers.heading")}
          />
          <ForwardLink to={`/settings/chat-servers/${id}/tags`} title={t("settings.tags.tags")} />
        </>
      )}
    </form>
  );
};

export default ChatServerForm;
