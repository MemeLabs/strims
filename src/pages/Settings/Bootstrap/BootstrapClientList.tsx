// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Error } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate } from "react-router";
import { useTitle } from "react-use";

import {
  BootstrapClient,
  BootstrapClient_ClientOptionsCase,
} from "../../../apis/strims/network/v1/bootstrap/bootstrap.pb";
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

interface BootstrapTableItemProps {
  client: BootstrapClient;
  onDelete: () => void;
  onDeleteError: (error: Error) => void;
}

const BootstrapTableItem = ({ client, onDelete, onDeleteError }: BootstrapTableItemProps) => {
  const { t } = useTranslation();
  const [, deleteClient] = useLazyCall("bootstrap", "deleteClient", {
    onComplete: onDelete,
    onError: onDeleteError,
  });

  const handleDelete = async () => {
    try {
      await deleteClient({ id: client.id });
    } catch {
      // The list shows error.
    }
  };

  let url: string;
  switch (client.clientOptions.case) {
    case BootstrapClient_ClientOptionsCase.WEBSOCKET_OPTIONS:
      url = client.clientOptions.websocketOptions.url;
      break;
    default:
      return null;
  }

  return (
    <tr>
      <TableCell truncate>
        <Link to={`/settings/bootstrap/clients/${client.id}`}>{url}</Link>
      </TableCell>
      <MenuCell>
        <MenuItem label={t("common.delete")} onClick={() => void handleDelete()} />
      </MenuCell>
    </tr>
  );
};

const BootstrapsList = () => {
  const { t } = useTranslation();
  useTitle(t("settings.bootstrap.title"));

  const [clientsRes, listClients] = useCall("bootstrap", "listClients");
  // A failed delete's error, until a delete succeeds.
  const [deleteError, setDeleteError] = useState<Error>(null);
  const handleDelete = () => {
    setDeleteError(null);
    void listClients();
  };

  if (clientsRes.loading) {
    return null;
  }
  if (!clientsRes.value?.bootstrapClients.length) {
    return <Navigate to="/settings/bootstrap/clients/new" />;
  }

  const rows = clientsRes.value?.bootstrapClients?.map((client) => {
    return (
      <BootstrapTableItem
        key={client.id.toString()}
        client={client}
        onDelete={handleDelete}
        onDeleteError={setDeleteError}
      />
    );
  });

  return (
    <>
      <TableTitleBar label={t("settings.bootstrap.heading")} backLink="/settings/bootstrap">
        <TableMenu label={t("common.create")}>
          <MenuLink
            label={t("settings.bootstrap.createClient")}
            to="/settings/bootstrap/clients/new"
          />
        </TableMenu>
      </TableTitleBar>
      {deleteError && (
        <div className="thing_form">
          <InputError error={formatError(deleteError) || t("settings.bootstrap.deleteError")} />
        </div>
      )}
      <Table>
        <thead>
          <tr>
            <th>{t("settings.form.url")}</th>
            <th></th>
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

export default BootstrapsList;
