// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./OutdatedNotice.scss";

import clsx from "clsx";
import React, { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { useSession } from "../contexts/Session";
import Button from "./Form/Button";
import { withTheme } from "./Theme";

interface OutdatedNoticeProps {
  className: string;
}

// The page in place of the app once a newer version of the program, in
// another tab, has stopped the page's node.
const OutdatedNotice: React.FC<OutdatedNoticeProps> = ({ className }) => {
  const { t } = useTranslation();
  return (
    <div className={clsx(className, "outdated_notice")}>
      <p className="outdated_notice__message">{t("outdated.message")}</p>
      <Button primary onClick={() => window.location.reload()}>
        {t("outdated.reload")}
      </Button>
    </div>
  );
};

const ThemedOutdatedNotice = withTheme(OutdatedNotice);

interface OutdatedGateProps {
  children: ReactNode;
}

// Its children, or the notice once the session's node is outdated.
export const OutdatedGate: React.FC<OutdatedGateProps> = ({ children }) => {
  const [{ outdated }] = useSession();
  return outdated ? <ThemedOutdatedNotice /> : <>{children}</>;
};

export default ThemedOutdatedNotice;
