// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { Tag } from "../../../apis/strims/chat/v1/chat.pb";
import { InputError } from "../../../components/Form";
import {
  MenuCell,
  MenuItem,
  MenuLink,
  Table,
  TableCell,
  TableMenu,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";

export interface ChatTagTableProps {
  serverId: bigint;
  tags: Tag[];
  onDelete: () => void;
}

const ChatTagTable: React.FC<ChatTagTableProps> = ({ serverId, tags, onDelete }) => {
  const { t } = useTranslation();
  const [{ error }, deleteChatTag] = useLazyCall("chatServer", "deleteTag", {
    onComplete: onDelete,
  });

  if (!tags) {
    return null;
  }

  const rows = tags.map((modifier) => {
    const handleDelete = async () => {
      try {
        await deleteChatTag({ serverId, id: modifier.id });
      } catch {
        // The table shows error.
      }
    };

    return (
      <tr key={modifier.id.toString()}>
        <TableCell>
          <Link to={`/settings/chat-servers/${serverId}/tags/${modifier.id}`}>{modifier.name}</Link>
        </TableCell>
        <MenuCell>
          <MenuItem label={t("common.delete")} onClick={() => void handleDelete()} />
        </MenuCell>
      </tr>
    );
  });
  return (
    <>
      {error && (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.tags.deleteError")} />
        </div>
      )}
      <Table>
        <thead>
          <tr>
            <th>{t("settings.form.title")}</th>
            <th></th>
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

const ChatTagList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ loading, value }, getTags] = useCall("chatServer", "listTags", {
    args: [{ serverId: BigInt(serverId) }],
  });

  if (loading) {
    return null;
  }
  if (!value?.tags.length) {
    return <Navigate to={`/settings/chat-servers/${serverId}/tags/new`} />;
  }
  return (
    <>
      <TableTitleBar
        label={t("settings.tags.heading")}
        backLink={`/settings/chat-servers/${serverId}`}
      >
        <TableMenu label={t("common.create")}>
          <MenuLink
            label={t("settings.tags.create")}
            to={`/settings/chat-servers/${serverId}/tags/new`}
          />
        </TableMenu>
      </TableTitleBar>
      <ChatTagTable serverId={BigInt(serverId)} tags={value.tags} onDelete={() => getTags()} />
    </>
  );
};

export default ChatTagList;
