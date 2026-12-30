// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import clsx from "clsx";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import createUrlRegexp from "url-regex-safe";

import { validNamePattern } from "../../lib/validation";
import { Button, ButtonSet, InputError, TextInput, ToggleInput } from "../Form";
import InternalLink from "../InternalLink";
import PairingTokenInput from "./PairingTokenInput";

export interface ProfileFormValues {
  name: string;
  password?: string;
  advanced: boolean;
  serverAddress?: string;
  unencrypted: boolean;
  persistLogin: boolean;
  pairingTokenString: string;
}

interface ProfileFormProps {
  onSubmit: (values: ProfileFormValues) => void;
  error?: string;
  secondaryVisible?: boolean;
  secondaryUri?: string;
  secondaryLabel?: string;
  submitLabel: string;
  defaultValues?: Partial<ProfileFormValues>;
  enablePairing?: boolean;
}

const ProfileForm: React.FC<ProfileFormProps> = ({
  onSubmit,
  error,
  secondaryVisible = true,
  secondaryUri,
  secondaryLabel,
  submitLabel,
  defaultValues,
  enablePairing,
}) => {
  const { t } = useTranslation();
  const { control, handleSubmit, watch } = useForm<ProfileFormValues>({
    mode: "onSubmit",
    defaultValues,
  });
  const advanced = watch("advanced");

  return (
    <form onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={error} />}
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("common.nameRequired"),
          },
          pattern: {
            value: validNamePattern,
            message: t("common.nameInvalid"),
          },
        }}
        label={t("landing.profileName")}
        name="name"
        placeholder={t("landing.profileNamePlaceholder")}
      />
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("landing.passwordRequired"),
          },
        }}
        label={t("landing.password")}
        name="password"
        placeholder={t("landing.passwordPlaceholder")}
        type="password"
        autoComplete="password"
      />
      <div
        className={clsx({
          "landing_page__accordion": true,
          "landing_page__accordion--enabled": advanced,
        })}
      >
        <ToggleInput control={control} label={t("landing.advanced")} name="advanced" />

        <div className="landing_page__accordion__content">
          <TextInput
            control={control}
            rules={{
              pattern: {
                value: createUrlRegexp(),
                message: t("landing.urlInvalid"),
              },
            }}
            label={t("landing.serverAddress")}
            name="serverAddress"
            placeholder="wss://next.strims.gg"
            // defaultValue={`wss://${location.host}/api`}
            // defaultValue={`wss://${location.host}/manage`}
          />
          <ToggleInput control={control} label={t("landing.stayLoggedIn")} name="persistLogin" />
          {enablePairing && <PairingTokenInput control={control} />}
        </div>
      </div>
      <ButtonSet>
        {secondaryVisible && <InternalLink to={secondaryUri}>{secondaryLabel}</InternalLink>}
        <Button primary>{submitLabel}</Button>
      </ButtonSet>
    </form>
  );
};

export default ProfileForm;
