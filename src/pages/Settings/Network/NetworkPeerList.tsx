// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React, { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router";
import { useTitle } from "react-use";

import { Peer } from "../../../apis/strims/network/v1/network.pb";
import { InputError } from "../../../components/Form";
import {
  MenuCell,
  MenuItem,
  Table,
  TableCell,
  TableHeader,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useClient } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";

interface NetworkTableProps {
  peers: Peer[];
  onChange: () => void;
}

const PeerTable: React.FC<NetworkTableProps> = ({ peers, onChange }) => {
  const { t } = useTranslation();
  const client = useClient();
  const [error, setError] = useState<string>(null);

  const sortedPeers = useMemo(
    () => (peers ? peers.sort((a, b) => a.alias.localeCompare(b.alias)) : []),
    [peers]
  );

  if (!peers) {
    return null;
  }

  // Runs a row's action, the list reloading after it; a failure shows above
  // the table until the next action.
  const act = async (failure: string, action: () => Promise<unknown>) => {
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(
        t("common.errorDetail", {
          what: failure,
          why: formatError(e) || t("common.unknownError"),
        })
      );
      return;
    }
    onChange();
  };

  const handleBan = ({ id, alias, isBanned }: Peer) =>
    act(
      isBanned
        ? t("settings.networkPeers.unbanError", { name: alias })
        : t("settings.networkPeers.banError", { name: alias }),
      () => client.network.togglePeerBan({ id, value: !isBanned })
    );
  const handleGrantInvitation = ({ id, alias }: Peer) =>
    act(t("settings.networkPeers.grantInvitationError", { name: alias }), () =>
      client.network.grantPeerInvitation({ id, count: 1 })
    );
  const handleResetRenameCooldown = ({ id, alias }: Peer) =>
    act(t("settings.networkPeers.resetCooldownError", { name: alias }), () =>
      client.network.resetPeerRenameCooldown({ id })
    );
  const handleDelete = ({ id, alias }: Peer) =>
    act(t("settings.networkPeers.deleteError", { name: alias }), () =>
      client.network.deletePeer({ id })
    );

  const rows = sortedPeers.map((peer) => {
    return (
      <tr key={peer.id.toString()}>
        <TableCell truncate>
          <Link to={peer.id.toString()}>{peer.alias}</Link>
        </TableCell>
        <TableCell showFor="md">
          {new Date(Number(peer.createdAt) * 1000).toLocaleString()}
        </TableCell>
        <TableCell>{peer.isBanned ? t("common.yes") : t("common.no")}</TableCell>
        <MenuCell>
          <MenuItem
            label={
              peer.isBanned ? t("settings.networkPeers.unban") : t("settings.networkPeers.ban")
            }
            onClick={() => void handleBan(peer)}
          />
          <MenuItem
            label={t("settings.networkPeers.grantInvitation")}
            onClick={() => void handleGrantInvitation(peer)}
          />
          <MenuItem
            label={t("settings.networkPeers.resetCooldown")}
            onClick={() => void handleResetRenameCooldown(peer)}
          />
          <MenuItem label={t("common.delete")} onClick={() => void handleDelete(peer)} />
        </MenuCell>
      </tr>
    );
  });

  return (
    <>
      {error && (
        <div className="thing_form">
          <InputError error={error} />
        </div>
      )}
      <Table>
        <thead>
          <tr>
            <th>{t("settings.form.name")}</th>
            <TableHeader showFor="md">{t("settings.networkPeers.createdAt")}</TableHeader>
            <th>{t("settings.networkPeers.banned")}</th>
            <th />
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

const NetworkPeerList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.network.title"));

  const { networkId } = useParams<"networkId">();
  const [{ loading, value, error }, listPeers] = useCall("network", "listPeers", {
    args: [{ networkId: BigInt(networkId) }],
  });

  if (loading) {
    return null;
  }
  return (
    <>
      <TableTitleBar
        label={t("settings.networkPeers.heading")}
        backLink={`/settings/networks/${networkId}`}
      />
      {error ? (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.networkPeers.loadError")} />
        </div>
      ) : (
        <PeerTable peers={value.peers} onChange={listPeers} />
      )}
    </>
  );
};

export default NetworkPeerList;
