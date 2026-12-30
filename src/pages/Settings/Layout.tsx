// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./Layout.scss";

import clsx from "clsx";
import React, { ReactElement, Suspense, useCallback, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { NavLink, Outlet } from "react-router";

import LoadingPlaceholder from "../../components/LoadingPlaceholder";
import Scrollbars from "../../components/Scrollbars";
import SwipablePanel from "../../components/SwipablePanel";
import { useCall } from "../../contexts/FrontendApi";

export interface NavProps {
  open?: boolean;
  onToggle?: (value?: boolean) => void;
}

export const Nav: React.FC<NavProps> = ({ open, onToggle }) => {
  const { t } = useTranslation();
  const [videoIngressIsSupported] = useCall("videoIngress", "isSupported");
  const [hlsEgressIsSupported] = useCall("hlsEgress", "isSupported");

  const linkClassName = ({ isActive }: { isActive: boolean }) =>
    clsx({
      "settings__nav__link": true,
      "settings__nav__link--active": isActive,
    });

  const onLinkClick = useCallback(() => onToggle?.(), []);

  return (
    <SwipablePanel
      className={clsx("settings__nav", {
        "settings__nav--loading": videoIngressIsSupported.loading || hlsEgressIsSupported.loading,
      })}
      open={open}
      onToggle={onToggle}
      dragThreshold={100}
      direction="right"
    >
      <NavLink className={linkClassName} onClick={onLinkClick} to="profile">
        {t("settings.profile.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="appearance">
        {t("settings.appearance.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="networks">
        {t("settings.network.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="bootstrap">
        {t("settings.bootstrap.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="chat-servers">
        {t("settings.chat.heading")}
      </NavLink>
      {videoIngressIsSupported.value?.supported && (
        <NavLink className={linkClassName} onClick={onLinkClick} to="video/ingress">
          {t("settings.videoIngress.heading")}
        </NavLink>
      )}
      {hlsEgressIsSupported.value?.supported && (
        <NavLink className={linkClassName} onClick={onLinkClick} to="video/egress">
          {t("settings.videoEgress.heading")}
        </NavLink>
      )}
      <NavLink className={linkClassName} onClick={onLinkClick} to="autoseed/config">
        {t("settings.autoseed.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="vnic">
        {t("settings.vnic.heading")}
      </NavLink>
      <NavLink className={linkClassName} onClick={onLinkClick} to="debug">
        {t("settings.debug.heading")}
      </NavLink>
    </SwipablePanel>
  );
};

interface SettingsLayoutProps {
  nav?: ReactElement;
  onClose?: () => void;
}

const SettingsLayout: React.FC<SettingsLayoutProps> = ({ nav = <Nav />, onClose }) => {
  useEffect(() => () => onClose?.(), []);

  return (
    <div className="settings">
      {nav}
      <div className="settings__body">
        <Suspense fallback={<LoadingPlaceholder />}>
          <Scrollbars autoHide={true}>
            <main className="settings__content">
              <Outlet />
            </main>
          </Scrollbars>
        </Suspense>
      </div>
    </div>
  );
};

export default SettingsLayout;
