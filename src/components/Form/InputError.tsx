// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./InputError.scss";

import React from "react";
import { FieldError } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { FiAlertTriangle } from "react-icons/fi";

import { formatError } from "../../lib/rpcError";

export interface InputErrorProps {
  error: FieldError | Error | string;
}

const InputError: React.FC<InputErrorProps> = ({ error }) => {
  const { t } = useTranslation();
  if (!error) {
    return null;
  }

  const message =
    (typeof error === "string" ? error : formatError(error)) || t("common.invalidValue");

  return (
    <span className="input_error">
      <FiAlertTriangle className="input_error__icon" />
      <span className="input_error__text">{message}</span>
    </span>
  );
};

export default InputError;
