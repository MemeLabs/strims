// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./AddNetworkModal.scss";

import React from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { MdClose } from "react-icons/md";

import { CreateServerResponse } from "../apis/strims/network/v1/network.pb";
import { Button, ImageInput, ImageValue, InputError, TextInput } from "../components/Form";
import { useLazyCall } from "../contexts/FrontendApi";
import { useSession } from "../contexts/Session";
import { fromFormImageValue } from "../lib/image";
import { formatError } from "../lib/rpcError";

interface AddNetworkModalProps {
  onCreate: (res: CreateServerResponse) => void;
  onClose: () => void;
}

interface AddNetworkFormData {
  name: string;
  icon: ImageValue;
}

const AddNetworkModal: React.FC<AddNetworkModalProps> = ({ onCreate, onClose }) => {
  const { t } = useTranslation();
  const [{ profile }] = useSession();

  const [{ error, loading }, createNetwork] = useLazyCall("network", "createServer", {
    onComplete: onCreate,
  });
  const { control, handleSubmit } = useForm<AddNetworkFormData>({
    mode: "onBlur",
  });

  // A refused call shows its error in the form: the submit doesn't reject.
  const onSubmit = handleSubmit(({ name, icon }) =>
    createNetwork({
      name,
      icon: icon ? fromFormImageValue(icon) : null,
    }).catch(() => undefined)
  );

  return (
    <div className="add_network_modal">
      <div className="add_network_modal__background" onClick={onClose} />
      <div className="add_network_modal__window">
        <button className="add_network_modal__close_button" onClick={onClose}>
          <MdClose size={24} />
        </button>
        <form onSubmit={onSubmit}>
          <div className="add_network_modal__body">
            <h1 className="create_network__title">{t("addNetwork.createTitle")}</h1>
            <div className="create_network__description">{t("addNetwork.createDescription")}</div>
            {error && <InputError error={formatError(error) || t("addNetwork.createError")} />}
            <div className="create_network__avatar">
              <ImageInput name="icon" classNameBase="input_avatar" control={control} />
            </div>
            <TextInput
              control={control}
              rules={{ required: true }}
              label={t("addNetwork.name")}
              name="name"
              defaultValue={profile ? t("addNetwork.defaultName", { name: profile.name }) : ""}
              placeholder={t("addNetwork.name")}
            />
          </div>
          <div className="add_network_modal__footer">
            <Button primary disabled={loading}>
              {t("common.create")}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
};

export default AddNetworkModal;
