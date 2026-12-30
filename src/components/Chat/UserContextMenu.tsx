// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./UserContextMenu.scss";

import { Base64 } from "js-base64";
import { isEqual } from "lodash";
import React, { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { FiX } from "react-icons/fi";
import { HiOutlineUser } from "react-icons/hi";

import monkey from "../../../assets/directory/monkey.png";
import { Message_DirectoryRef } from "../../apis/strims/chat/v1/chat.pb";
import { useChat, useRoom } from "../../contexts/Chat";
import { useCall, useClient } from "../../contexts/FrontendApi";
import { useErrorToast } from "../../contexts/Notification";
import { useSession } from "../../contexts/Session";
import { useOpenListing } from "../../hooks/directory";
import { useStableCallback } from "../../hooks/useStableCallback";
import { getDirectoryRefColor } from "../../lib/chat";
import { formatNumber } from "../../lib/number";
import { MenuItem, useContextMenu } from "../ContextMenu";
import SnippetImage from "../Directory/SnippetImage";

interface UserContextMenuItemsProps {
  nick: string;
  peerKey: Uint8Array;
  viewedListing: Message_DirectoryRef;
  onClose: () => void;
}

const UserContextMenuItems: React.FC<UserContextMenuItemsProps> = ({
  nick,
  peerKey,
  viewedListing,
  onClose,
}) => {
  const { t } = useTranslation();
  const client = useClient();
  const [{ uiConfigHighlights, uiConfigIgnores }, { openWhispers }] = useChat();
  const [, { getNetworkKeys }] = useRoom();

  const handleWhisperClick = useStableCallback(() => {
    openWhispers(peerKey, getNetworkKeys(), nick);
    onClose();
  });

  const highlighted = uiConfigHighlights.has(Base64.fromUint8Array(peerKey, true));
  const ignored = uiConfigIgnores.has(Base64.fromUint8Array(peerKey, true));
  const [networkKey] = getNetworkKeys();

  // The menu closes at once: a failed call says so in a toast.
  const errorToast = useErrorToast();

  const handleHighlightClick = useStableCallback(() => {
    if (highlighted) {
      client.chat
        .unhighlight({ networkKey, peerKey })
        .catch(errorToast(t("chat.user.unhighlightError", { name: nick })));
    } else {
      client.chat
        .highlight({ networkKey, alias: nick })
        .catch(errorToast(t("chat.user.highlightError", { name: nick })));
    }
    onClose();
  });

  const handleIgnoreClick = useStableCallback(() => {
    if (ignored) {
      client.chat
        .unignore({ networkKey, peerKey })
        .catch(errorToast(t("chat.user.unignoreError", { name: nick })));
    } else {
      client.chat
        .ignore({ networkKey, alias: nick })
        .catch(errorToast(t("chat.user.ignoreError", { name: nick })));
    }
    onClose();
  });

  return (
    <>
      <ListingMenuItem viewedListing={viewedListing} onClick={onClose} />
      <TagMenuItem nick={nick} peerKey={peerKey} onClick={onClose} />
      <MenuItem onClick={handleHighlightClick}>
        {highlighted ? t("chat.user.unhighlight") : t("chat.user.highlight")}
      </MenuItem>
      <MenuItem onClick={handleIgnoreClick}>
        {ignored ? t("chat.user.unignore") : t("chat.user.ignore")}
      </MenuItem>
      <MenuItem onClick={handleWhisperClick}>{t("chat.user.whisper")}</MenuItem>
    </>
  );
};

interface ListingMenuItemProps {
  viewedListing: Message_DirectoryRef;
  onClick: () => void;
}

const ListingMenuItem: React.FC<ListingMenuItemProps> = ({ viewedListing, onClick }) => {
  const { t } = useTranslation();
  if (!viewedListing) {
    return null;
  }

  const { directoryId, listing, networkKey } = viewedListing;

  const openListing = useOpenListing();
  const handleClick = useCallback(() => {
    openListing(Base64.fromUint8Array(networkKey, true), listing);
    onClick();
  }, [networkKey, listing]);

  const [res] = useCall("directory", "getListing", {
    args: [{ query: { query: { id: directoryId } }, networkKey }],
  });

  if (!res.value?.snippet) {
    return null;
  }

  const { snippet, userCount } = res.value;
  const count = Number(snippet.userCount);
  const audience = snippet.live
    ? t("directory.viewerCount", { count, shown: formatNumber(count) })
    : t("directory.viewCount", { count, shown: formatNumber(count) });

  return (
    <MenuItem className="user_context_menu__listing" onClick={handleClick}>
      <div>
        <div
          className="user_context_menu__listing__image_frame"
          style={{ "--channel-color": getDirectoryRefColor(viewedListing) }}
        >
          <SnippetImage
            className="user_context_menu__listing__image"
            fallback={monkey}
            source={snippet.thumbnail}
          />
          <span className="user_context_menu__listing__viewers" title={audience}>
            <HiOutlineUser />
            {formatNumber(userCount)}
          </span>
        </div>
      </div>
      <div className="user_context_menu__listing__label">
        <div className="user_context_menu__listing__channel">
          <SnippetImage
            className="user_context_menu__listing__channel_logo"
            fallback={monkey}
            source={snippet.channelLogo}
          />
          <span className="user_context_menu__listing__channel_name">{snippet.channelName}</span>
        </div>
        <span className="user_context_menu__listing__title">{snippet.title}</span>
      </div>
    </MenuItem>
  );
};

interface TagMenuItemProps {
  nick: string;
  peerKey: Uint8Array;
  onClick: () => void;
}

const TagMenuItem: React.FC<TagMenuItemProps> = ({ nick, peerKey, onClick }) => {
  const { t } = useTranslation();
  const client = useClient();
  const [, { getNetworkKeys }] = useRoom();
  const errorToast = useErrorToast();

  const [networkKey] = getNetworkKeys();

  const handleTagClick = useStableCallback((e: React.MouseEvent<HTMLElement>) => {
    const color = e.currentTarget.dataset["color"];
    if (color) {
      client.chat
        .tag({ networkKey, alias: nick, color })
        .catch(errorToast(t("chat.user.tagError", { name: nick })));
    } else {
      client.chat
        .untag({ networkKey, peerKey })
        .catch(errorToast(t("chat.user.untagError", { name: nick })));
    }
    onClick();
  });

  const buttons = ["red", "orange", "green", "purple", "blue", "yellow"].map((color) => (
    <button
      key={color}
      className="user_context_menu__tag__item"
      data-color={color}
      style={{ "--fill-color": color }}
      onClick={handleTagClick}
    />
  ));

  return (
    <MenuItem className="user_context_menu__tag" component="div">
      <span className="user_context_menu__tag__label">{t("chat.user.tag")}</span>
      <button className="user_context_menu__tag__untag" onClick={handleTagClick}>
        <FiX />
      </button>
      {buttons}
    </MenuItem>
  );
};

interface UseUserContextMenuOptions {
  nick: string;
  peerKey: Uint8Array;
  viewedListing: Message_DirectoryRef;
}

export const useUserContextMenu = ({ nick, peerKey, viewedListing }: UseUserContextMenuOptions) => {
  const { Menu, isOpen, openMenu, closeMenu } = useContextMenu();

  const UserContextMenu = useCallback(
    () =>
      isOpen && (
        <Menu>
          <UserContextMenuItems
            nick={nick}
            peerKey={peerKey}
            viewedListing={viewedListing}
            onClose={closeMenu}
          />
        </Menu>
      ),
    [isOpen]
  );

  const [{ profile }] = useSession();
  const disabled = useMemo(() => isEqual(profile.key.public, peerKey), []);

  const openUserContextMenu = (e: React.MouseEvent) => {
    if (!disabled) {
      openMenu(e);
    }
  };

  return { UserContextMenu, openUserContextMenu, disabled };
};
