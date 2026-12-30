// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import { Button, ButtonSet, InputError, TextInput } from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";
import { validNamePattern } from "../../../lib/validation";
import ForwardLink from "../ForwardLink";

export interface NetworkFormData {
  alias: string;
}

export interface NetworkFormProps {
  onSubmit: (data: NetworkFormData) => void;
  error: Error;
  loading: boolean;
  networkId: bigint;
  showDirectoryFormLink: boolean;
  values?: NetworkFormData;
}

const NetworkForm: React.FC<NetworkFormProps> = ({
  onSubmit,
  error,
  loading,
  networkId,
  showDirectoryFormLink,
  values,
}) => {
  const { t } = useTranslation();
  const { control, handleSubmit } = useForm<{
    alias: string;
  }>({
    mode: "onBlur",
    defaultValues: {
      alias: "",
      ...values,
    },
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.network.joinError")} />}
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
        description={t("inviteAuth.aliasDescription")}
      />
      <ButtonSet>
        <Button disabled={loading}>{t("settings.network.update")}</Button>
      </ButtonSet>
      {showDirectoryFormLink && (
        <>
          <ForwardLink
            to={`/settings/networks/${networkId}/directory`}
            title={t("settings.network.directory")}
          />
          <ForwardLink
            to={`/settings/networks/${networkId}/icon`}
            title={t("settings.network.icon")}
          />
          <ForwardLink
            to={`/settings/networks/${networkId}/peers`}
            title={t("settings.network.peers")}
          />
          <ForwardLink
            to={`/settings/networks/${networkId}/alias-reservations`}
            title={t("settings.network.aliases")}
          />
        </>
      )}
    </form>
  );
};

export default NetworkForm;
