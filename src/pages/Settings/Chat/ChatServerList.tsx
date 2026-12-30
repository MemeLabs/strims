// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate } from "react-router";
import { useTitle } from "react-use";

import { Server } from "../../../apis/strims/chat/v1/chat.pb";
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

interface ChatServerTableProps {
  servers: Server[];
  onDelete: () => void;
}

const ChatServerTable: React.FC<ChatServerTableProps> = ({ servers, onDelete }) => {
  const { t } = useTranslation();
  const [{ error }, deleteChatServer] = useLazyCall("chatServer", "deleteServer", {
    onComplete: onDelete,
  });

  if (!servers) {
    return null;
  }

  const rows = servers.map((server) => {
    const handleDelete = async () => {
      try {
        await deleteChatServer({ id: server.id });
      } catch {
        // The table shows error.
      }
    };

    return (
      <tr key={server.id.toString()}>
        <TableCell>
          <Link to={`/settings/chat-servers/${server.id}`}>
            {server.room.name || t("settings.form.untitled")}
          </Link>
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
          <InputError error={formatError(error) || t("settings.chat.deleteError")} />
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

const ChatServerList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const [{ loading, value }, getServers] = useCall("chatServer", "listServers");

  if (loading) {
    return null;
  }
  if (!value?.servers.length) {
    return <Navigate to="/settings/chat-servers/new" />;
  }
  return (
    <>
      <TableTitleBar label={t("settings.chat.heading")}>
        <TableMenu label={t("common.create")}>
          <MenuLink label={t("settings.chat.create")} to="/settings/chat-servers/new" />
        </TableMenu>
      </TableTitleBar>
      <ChatServerTable servers={value.servers} onDelete={() => getServers()} />
    </>
  );
};

export default ChatServerList;
