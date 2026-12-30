// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import { TFunction } from "i18next";
import React from "react";
import { SubmitHandler, useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import {
  Button,
  ButtonSet,
  CreatableSelectInput,
  ImageInput,
  ImageValue,
  InputError,
  InputLabel,
  NetworkSelectInput,
  SelectInput,
  SelectOption,
  TextAreaInput,
  TextInput,
} from "../../../components/Form";
import { formatError } from "../../../lib/rpcError";

export interface VideoChannelFormData {
  channelName: string;
  channelLogo: ImageValue;
  title: string;
  description: string;
  tags: Array<SelectOption<string>>;
  networkKey: string;
  themeColor: SelectOption<number>;
}

export interface VideoChannelFormProps {
  values?: VideoChannelFormData;
  onSubmit: SubmitHandler<VideoChannelFormData>;
  error: Error;
  loading: boolean;
  submitLabel: string;
}

export const themeColorOptions = [
  {
    value: 0x000000,
    label: "black",
  },
  {
    value: 0xff0000,
    label: "red",
  },
  {
    value: 0x00ff00,
    label: "green",
  },
  {
    value: 0x0000ff,
    label: "blue",
  },
];

const themeColorLabel = (t: TFunction, { value, label }: SelectOption<number>) => {
  switch (value) {
    case 0x000000:
      return t("common.color.black");
    case 0xff0000:
      return t("common.color.red");
    case 0x00ff00:
      return t("common.color.green");
    case 0x0000ff:
      return t("common.color.blue");
    default:
      return label;
  }
};

const VideoChannelForm: React.FC<VideoChannelFormProps> = ({
  values,
  onSubmit,
  error,
  loading,
  submitLabel,
}) => {
  const { t } = useTranslation();
  const { handleSubmit, control, formState } = useForm<VideoChannelFormData>({
    mode: "onBlur",
    defaultValues: {
      title: "",
      description: "",
      tags: [],
      networkKey: "",
      ...values,
    },
  });

  return (
    <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
      {error && <InputError error={formatError(error) || t("settings.videoChannel.saveError")} />}
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.videoChannel.nameRequired"),
          },
          maxLength: {
            value: 100,
            message: t("settings.videoChannel.nameTooLong"),
          },
        }}
        label={t("settings.videoChannel.name")}
        placeholder={t("settings.videoChannel.name")}
        name="channelName"
      />
      <InputLabel required={true} text={t("settings.videoChannel.logo")} component="div">
        <ImageInput
          control={control}
          name="channelLogo"
          // A snippet image encodes to at most 32 KiB, its fields included.
          maxSize={32 * 1024 - 64}
          rules={{
            required: {
              value: true,
              message: t("settings.videoChannel.logoRequired"),
            },
          }}
        />
      </InputLabel>
      <TextInput
        control={control}
        rules={{
          required: {
            value: true,
            message: t("settings.form.titleRequired"),
          },
          maxLength: {
            value: 100,
            message: t("settings.form.titleTooLong"),
          },
        }}
        label={t("settings.form.title")}
        placeholder={t("settings.form.title")}
        name="title"
      />
      <TextAreaInput
        control={control}
        rules={{
          maxLength: {
            value: 500,
            message: t("settings.videoChannel.descriptionTooLong"),
          },
        }}
        label={t("settings.videoChannel.description")}
        placeholder={t("settings.videoChannel.description")}
        name="description"
      />
      <SelectInput
        control={control}
        options={themeColorOptions}
        getOptionLabel={(option: SelectOption<number>) => themeColorLabel(t, option)}
        name="themeColor"
        label={t("settings.videoChannel.themeColor")}
      />
      <CreatableSelectInput
        control={control}
        name="tags"
        label={t("settings.videoChannel.tags")}
        placeholder={t("settings.videoChannel.tags")}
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
    </form>
  );
};

export default VideoChannelForm;
