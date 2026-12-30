// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React, { useEffect, useMemo } from "react";
import { FormProvider, useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";

import {
  Button,
  ButtonSet,
  CreatableSelectInput,
  ImageInput,
  ImageValue,
  InputError,
  InputLabel,
  SelectInput,
  SelectOption,
  TextInput,
  ToggleInput,
} from "../../../components/Form";
import {
  ChatStyleSheetFormData,
  ChatStyleSheetInput,
} from "../../../components/Settings/ChatStyleSheet";
import { useCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";
import { ScaleOption, scaleOptions } from "./utils";

export interface ChatEmoteFormData extends ChatStyleSheetFormData {
  name: string;
  image: ImageValue;
  scale: ScaleOption;
  contributor: string;
  contributorLink: string;
  extraWrapCount: number;
  wrapAdjacent: boolean;
  animated: boolean;
  animationFrameCount: number;
  animationDuration: number;
  animationIterationCount: number;
  animationEndOnFrame: number;
  animationLoopForever: boolean;
  animationAlternateDirection: boolean;
  defaultModifiers: SelectOption<string>[];
  labels: SelectOption<string>[];
  enable: boolean;
}

export interface ChatEmoteFormProps {
  onSubmit?: (data: ChatEmoteFormData) => void;
  onChange?: (data: ChatEmoteFormData) => void;
  error?: Error;
  loading?: boolean;
  serverId?: bigint;
  values?: ChatEmoteFormData;
  submitLabel: string;
}

const noop = () => undefined;

const ChatEmoteForm: React.FC<ChatEmoteFormProps> = ({
  onSubmit = noop,
  onChange = noop,
  error = null,
  loading = false,
  serverId = BigInt(0),
  values = {},
  submitLabel,
}) => {
  const { t } = useTranslation();
  const formMethods = useForm<ChatEmoteFormData>({
    mode: "onBlur",
    defaultValues: {
      scale: scaleOptions[0],
      ...values,
    },
  });
  const { handleSubmit, control, watch } = formMethods;

  const formValues = watch();
  useEffect(() => onChange?.(formValues), [formValues]);

  const animated = watch("animated");

  const [listModifiersRes] = useCall("chatServer", "listModifiers", { args: [{ serverId }] });
  const modifierOptions: SelectOption<string>[] = useMemo(
    () => listModifiersRes.value?.modifiers.map(({ name }) => ({ label: name, value: name })),
    [listModifiersRes.value]
  );

  const [listLabelsRes] = useCall("chatServer", "listEmoteLabels", { args: [{ serverId }] });
  const labelOptions: SelectOption<string>[] = useMemo(
    () => listLabelsRes.value?.labels.map((label) => ({ label, value: label })),
    [listLabelsRes.value]
  );

  return (
    <FormProvider {...formMethods}>
      <form className="thing_form" onSubmit={handleSubmit(onSubmit)}>
        {error && <InputError error={formatError(error) || t("settings.emotes.saveError")} />}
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
          placeholder={t("settings.emotes.namePlaceholder")}
        />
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
        <SelectInput
          control={control}
          name="scale"
          label={t("settings.emotes.scale")}
          options={scaleOptions}
          isSearchable={false}
        />
        <TextInput control={control} label={t("settings.emotes.contributor")} name="contributor" />
        <TextInput
          control={control}
          label={t("settings.emotes.contributorLink")}
          name="contributorLink"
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
        <ToggleInput
          control={control}
          label={t("settings.emotes.wrapAdjacent")}
          name="wrapAdjacent"
        />
        <ChatStyleSheetInput />
        <ToggleInput control={control} label={t("settings.emotes.animated")} name="animated" />
        <TextInput
          control={control}
          label={t("settings.emotes.frameCount")}
          name="animationFrameCount"
          type="number"
          disabled={!animated}
        />
        <TextInput
          control={control}
          label={t("settings.emotes.duration")}
          name="animationDuration"
          type="number"
          disabled={!animated}
        />
        <TextInput
          control={control}
          label={t("settings.emotes.loops")}
          name="animationIterationCount"
          type="number"
          disabled={!animated}
        />
        <TextInput
          control={control}
          label={t("settings.emotes.endOnFrame")}
          name="animationEndOnFrame"
          type="number"
          disabled={!animated}
        />
        <ToggleInput
          control={control}
          label={t("settings.emotes.loopForever")}
          name="animationLoopForever"
          disabled={!animated}
        />
        <ToggleInput
          control={control}
          label={t("settings.emotes.alternate")}
          name="animationAlternateDirection"
          disabled={!animated}
        />
        <CreatableSelectInput
          control={control}
          name="defaultModifiers"
          label={t("settings.emotes.defaultModifiers")}
          placeholder={t("settings.emotes.modifiersPlaceholder")}
          options={modifierOptions}
        />
        <CreatableSelectInput
          control={control}
          name="labels"
          label={t("settings.form.labels")}
          options={labelOptions}
        />
        <ToggleInput control={control} label={t("settings.form.enable")} name="enable" />
        <ButtonSet>
          <Button disabled={loading}>{submitLabel}</Button>
        </ButtonSet>
      </form>
    </FormProvider>
  );
};

export default ChatEmoteForm;
