// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "./ChatEmoteList.scss";

import { escapeRegExp } from "lodash";
import React, {
  ChangeEvent,
  MutableRefObject,
  ReactNode,
  useCallback,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { BsDot, BsThreeDots } from "react-icons/bs";
import { Link, Navigate, useParams } from "react-router";
import { useTitle } from "react-use";

import { Emote, ListEmotesRequest_Part } from "../../../apis/strims/chat/v1/chat.pb";
import { InputError } from "../../../components/Form";
import Label from "../../../components/Settings/Label";
import Search from "../../../components/Settings/Search";
import {
  CheckboxCell,
  CheckboxHeader,
  MenuCell,
  MenuHr,
  MenuItem,
  MenuLink,
  Table,
  TableCell,
  TableHeader,
  TableMenu,
  TableState,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useClient, useLazyCall } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";

export interface ChatEmoteTableProps {
  serverId: bigint;
  emotes: Emote[];
  onDelete: () => void;
  search: string;
  tableRef: MutableRefObject<TableState>;
}

const ChatEmoteTable: React.FC<ChatEmoteTableProps> = ({
  serverId,
  emotes,
  onDelete,
  search,
  tableRef,
}) => {
  const { t } = useTranslation();
  const [{ error }, deleteChatEmote] = useLazyCall("chatServer", "deleteEmote", {
    onComplete: onDelete,
  });

  if (!emotes) {
    return null;
  }

  const pattern = new RegExp(escapeRegExp(search), "i");
  const rows: ReactNode[] = [];
  for (const emote of emotes) {
    if (!emote.name.match(pattern) && !emote.labels.some((l) => l.match(pattern))) {
      continue;
    }

    const handleDelete = async () => {
      try {
        await deleteChatEmote({ serverId, id: emote.id });
      } catch {
        // The table shows error.
      }
    };

    rows.push(
      <tr key={emote.id.toString()}>
        <CheckboxCell name="id" id={emote.id} />
        <TableCell className="chat_emote_list__enable_cell">
          {emote.enable && <BsDot className="chat_emote_list__enable_indicator" />}
        </TableCell>
        <TableCell>
          <Link to={`/settings/chat-servers/${serverId}/emotes/${emote.id}`}>{emote.name}</Link>
        </TableCell>
        <TableCell showFor="md">
          {emote.labels.map((l) => (
            <Label key={l}>{l}</Label>
          ))}
        </TableCell>
        <MenuCell>
          <MenuItem label={t("common.delete")} onClick={() => void handleDelete()} />
        </MenuCell>
      </tr>
    );
  }
  return (
    <>
      {error && (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.emotes.deleteError")} />
        </div>
      )}
      <Table ref={tableRef}>
        <thead>
          <tr>
            <CheckboxHeader name="id" />
            <th></th>
            <th>{t("settings.form.title")}</th>
            <TableHeader showFor="md"></TableHeader>
            <th></th>
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

const ChatEmoteList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.chat.title"));

  const { serverId } = useParams<"serverId">();
  const [{ loading, value }, getEmotes] = useCall("chatServer", "listEmotes", {
    args: [
      {
        serverId: BigInt(serverId),
        parts: [ListEmotesRequest_Part.PART_META],
      },
    ],
  });

  const [search, setSearch] = useState("");
  const handleSearchChange = useCallback((e: ChangeEvent<HTMLInputElement>) => {
    setSearch(e.currentTarget.value);
  }, []);

  const table = useRef<TableState>(null);
  const client = useClient();
  // The list reloads after an update; a failure shows above the table until
  // the next update.
  const [updateError, setUpdateError] = useState<string>(null);
  const updateEmotesEnabled = async (value: boolean): Promise<void> => {
    setUpdateError(null);
    try {
      await client.chatServer.updateEmotes({
        serverId: BigInt(serverId),
        ids: [...new Set(table.current.values.get("id"))],
        enable: { value },
      });
    } catch (e) {
      setUpdateError(
        t("common.errorDetail", {
          what: value ? t("settings.emotes.enableError") : t("settings.emotes.disableError"),
          why: formatError(e) || t("common.unknownError"),
        })
      );
      return;
    }
    void getEmotes();
  };

  const handleEnableClick = useCallback(() => void updateEmotesEnabled(true), []);
  const handleDisableClick = useCallback(() => void updateEmotesEnabled(false), []);

  if (loading) {
    return null;
  }
  if (!value?.emotes.length) {
    return <Navigate to={`/settings/chat-servers/${serverId}/emotes/new`} />;
  }
  return (
    <>
      <TableTitleBar
        label={t("settings.emotes.heading")}
        backLink={`/settings/chat-servers/${serverId}`}
      >
        <Search onChange={handleSearchChange} placeholder={t("common.search")} />
        <TableMenu label={<BsThreeDots />}>
          <MenuItem label={t("settings.emotes.enableSelected")} onClick={handleEnableClick} />
          <MenuItem label={t("settings.emotes.disableSelected")} onClick={handleDisableClick} />
          <MenuHr />
          <MenuLink
            label={t("settings.emotes.create")}
            to={`/settings/chat-servers/${serverId}/emotes/new`}
          />
          <MenuLink
            label={t("settings.emotes.createSeveral")}
            to={`/settings/chat-servers/${serverId}/emotes/new-bulk`}
          />
        </TableMenu>
      </TableTitleBar>
      {updateError && (
        <div className="thing_form">
          <InputError error={updateError} />
        </div>
      )}
      <ChatEmoteTable
        serverId={BigInt(serverId)}
        emotes={value.emotes}
        onDelete={() => getEmotes()}
        search={search}
        tableRef={table}
      />
    </>
  );
};

export default ChatEmoteList;
