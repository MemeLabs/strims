// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./Search.scss";

import clsx from "clsx";
import React, { ComponentProps } from "react";
import { useTranslation } from "react-i18next";
import { FiSearch } from "react-icons/fi";

const Search: React.FC<ComponentProps<"input">> = ({ className, ...props }) => {
  const { t } = useTranslation();
  return (
    <label className={clsx("settings_search", className)}>
      <input
        className="settings_search__input"
        type="search"
        {...props}
        placeholder={t("common.search")}
      />
      <FiSearch className="settings_search__icon" />
    </label>
  );
};

export default Search;
