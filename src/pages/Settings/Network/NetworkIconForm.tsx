// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import {
  Button,
  ButtonSet,
  ImageInput,
  ImageValue,
  InputError,
  InputLabel,
} from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface NetworkIconFormData {
  image: ImageValue;
}

export interface NetworkIconFormProps {
  onSubmit: (data: NetworkIconFormData) => void;
  error: Error;
  loading: boolean;
  values?: NetworkIconFormData;
  submitLabel: string;
}

const NetworkIconForm: React.FC<NetworkIconFormProps> = ({
  onSubmit,
  error,
  loading,
  values = {},
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control } = useForm<NetworkIconFormData>({
    mode: "onBlur",
    defaultValues: values,
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.network.iconError")} />}
      <InputLabel required={true} text={t("settings.form.image")} component="div">
        <ImageInput
          control={control}
          name="image"
          maxSize={10485764}
          rules={{
            required: {
              value: true,
              message: t("settings.form.imageRequired"),
            },
          }}
        />
      </InputLabel>
      <ButtonSet>
        <Button disabled={loading}>{submitLabel}</Button>
      </ButtonSet>
    </form>
  );
};

export default NetworkIconForm;
