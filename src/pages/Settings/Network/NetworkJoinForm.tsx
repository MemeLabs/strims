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
import { validNamePattern } from "../../../lib/validation";

const JoinForm: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.network.title"));

  const navigate = useNavigate();
  const [{ value }] = useCall("network", "list");
  const [{ error, loading }, create] = useLazyCall("network", "createNetworkFromInvitation", {
    onComplete: () => navigate("/settings/networks", { replace: true }),
  });
  const { control, handleSubmit } = useForm<{
    invitationB64: string;
    alias: string;
  }>({
    mode: "onBlur",
  });

  const onSubmit = handleSubmit(async ({ alias, invitationB64 }) => {
    try {
      await create({
        alias,
        invitation: { invitationB64 },
      });
    } catch {
      // The form shows error.
    }
  });

  return (
    <>
      <TableTitleBar
        label={t("settings.network.join")}
        backLink={!!value?.networks.length && "/settings/networks"}
      />
      <form className="thing_form" onSubmit={onSubmit}>
        {error && <InputError error={formatError(error) || t("settings.network.joinError")} />}
        <TextInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("addNetwork.inviteRequired"),
            },
            pattern: {
              value: /^[a-zA-Z0-9+/]+={0,2}$/,
              message: t("addNetwork.inviteInvalid"),
            },
          }}
          label={t("addNetwork.invite")}
          name="invitationB64"
          placeholder={t("addNetwork.invitePlaceholder")}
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
          <Button disabled={loading}>{t("settings.network.join")}</Button>
        </ButtonSet>
      </form>
    </>
  );
};

export default JoinForm;
