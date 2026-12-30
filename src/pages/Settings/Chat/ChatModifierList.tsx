// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { Modifier } from "../../../apis/strims/chat/v1/chat.pb";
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

export interface ChatModifierTableProps {
  serverId: bigint;
  modifiers: Modifier[];
  onDelete: () => void;
}

const ChatModifierTable: React.FC<ChatModifierTableProps> = ({ serverId, modifiers, onDelete }) => {
  const { t } = useTranslation();
  const [{ error }, deleteChatModifier] = useLazyCall("chatServer", "deleteModifier", {
    onComplete: onDelete,
  });

  if (!modifiers) {
    return null;
  }

  const rows = modifiers.map((modifier) => {
    const handleDelete = async () => {
      try {
        await deleteChatModifier({ serverId, id: modifier.id });
      } catch {
        // The table shows error.
      }
    };

    return (
      <tr key={modifier.id.toString()}>
        <TableCell>
          <Link to={`/settings/chat-servers/${serverId}/modifiers/${modifier.id}`}>
            {modifier.name}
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
          <InputError error={formatError(error) || t("settings.modifiers.deleteError")} />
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

const ChatModifierList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ loading, value }, getModifiers] = useCall("chatServer", "listModifiers", {
    args: [{ serverId: BigInt(serverId) }],
  });

  if (loading) {
    return null;
  }
  if (!value?.modifiers.length) {
    return <Navigate to={`/settings/chat-servers/${serverId}/modifiers/new`} />;
  }
  return (
    <>
      <TableTitleBar
        label={t("settings.modifiers.heading")}
        backLink={`/settings/chat-servers/${serverId}`}
      >
        <TableMenu label={t("common.create")}>
          <MenuLink
            label={t("settings.modifiers.create")}
            to={`/settings/chat-servers/${serverId}/modifiers/new`}
          />
        </TableMenu>
      </TableTitleBar>
      <ChatModifierTable
        serverId={BigInt(serverId)}
        modifiers={value.modifiers}
        onDelete={() => getModifiers()}
      />
    </>
  );
};

export default ChatModifierList;
