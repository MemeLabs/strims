// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { useTitle } from "react-use";

import { Network } from "../../../apis/strims/network/v1/network.pb";
import { InputError } from "../../../components/Form";
import {
  MenuCell,
  MenuItem,
  MenuLink,
  Table,
  TableCell,
  TableHeader,
  TableMenu,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useClient } from "../../../contexts/FrontendApi";
import { certificateBody, certificateRoot } from "../../../lib/certificate";
import { formatError } from "../../../lib/rpcError";
import PublishNetworkModal from "./PublishNetworkModal";

interface NetworkTableProps {
  networks: Network[];
  onDelete: () => void;
}

const NetworkTable: React.FC<NetworkTableProps> = ({ networks, onDelete }) => {
  const { t } = useTranslation();
  const client = useClient();
  const navigate = useNavigate();
  const [publishNetwork, setPublishNetwork] = useState<Network>();
  const [error, setError] = useState<string>(null);

  if (!networks) {
    return null;
  }

  const rows = networks.map((network) => {
    // The list reloads after a delete; a failure shows above the table
    // until the next delete.
    const handleDelete = async () => {
      setError(null);
      try {
        await client.network.delete({ id: network.id });
      } catch (e) {
        const name =
          certificateRoot(network.certificate).subject || t("settings.network.theNetwork");
        setError(
          t("common.errorDetail", {
            what: t("settings.network.deleteError", { name }),
            why: formatError(e) || t("common.unknownError"),
          })
        );
        return;
      }
      onDelete();
    };

    const handleCreateInvite = () => navigate(`${network.id}/invite`);

    const handlePublish = () => setPublishNetwork(network);

    return (
      <tr key={network.id.toString()}>
        <TableCell truncate>
          <Link to={network.id.toString()}>
            {certificateRoot(network.certificate).subject || t("common.unknown")}
          </Link>
        </TableCell>
        <TableCell showFor="md">
          {new Date(Number(certificateBody(network.certificate).notAfter) * 1000).toLocaleString()}
        </TableCell>
        <MenuCell>
          <MenuItem label={t("common.delete")} onClick={() => void handleDelete()} />
          <MenuItem label={t("settings.network.createInvite")} onClick={handleCreateInvite} />
          <MenuItem label={t("settings.network.publish")} onClick={handlePublish} />
        </MenuCell>
      </tr>
    );
  });

  const modal = publishNetwork && (
    <PublishNetworkModal network={publishNetwork} onClose={() => setPublishNetwork(null)} />
  );

  return (
    <>
      {modal}
      {error && (
        <div className="thing_form">
          <InputError error={error} />
        </div>
      )}
      <Table>
        <thead>
          <tr>
            <th>{t("settings.form.name")}</th>
            <TableHeader showFor="md">{t("settings.network.certificateExpires")}</TableHeader>
            <th></th>
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

const NetworkList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.network.title"));

  const [{ loading, value, error }, getServers] = useCall("network", "list");

  if (loading) {
    return null;
  }
  return (
    <>
      <TableTitleBar label={t("settings.network.heading")}>
        <TableMenu label={t("settings.network.add")}>
          <MenuLink label={t("settings.network.createNew")} to="/settings/networks/new" />
          <MenuLink label={t("settings.network.addInvite")} to="/settings/networks/join" />
        </TableMenu>
      </TableTitleBar>
      {error ? (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.network.loadError")} />
        </div>
      ) : (
        <NetworkTable networks={value.networks} onDelete={() => getServers()} />
      )}
    </>
  );
};

export default NetworkList;
