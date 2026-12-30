// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React, { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router";
import { useTitle } from "react-use";

import { AliasReservation } from "../../../apis/strims/network/v1/network.pb";
import { InputError } from "../../../components/Form";
import {
  MenuCell,
  MenuItem,
  Table,
  TableCell,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useClient } from "../../../contexts/FrontendApi";
import { formatError } from "../../../lib/rpcError";

interface NetworkTableProps {
  aliasReservations: AliasReservation[];
  onChange: () => void;
}

const AliasReservationTable: React.FC<NetworkTableProps> = ({ aliasReservations, onChange }) => {
  const { t } = useTranslation();
  const client = useClient();
  const [error, setError] = useState<string>(null);

  const sortedAliasReservations = useMemo(
    () =>
      aliasReservations ? aliasReservations.sort((a, b) => a.alias.localeCompare(b.alias)) : [],
    [aliasReservations]
  );

  if (!aliasReservations) {
    return null;
  }

  // The list reloads after a reset; a failure shows above the table until
  // the next reset.
  const handleResetCooldown = async ({ id, alias }: AliasReservation) => {
    setError(null);
    try {
      await client.network.resetAliasReservationCooldown({ id });
    } catch (e) {
      setError(
        t("common.errorDetail", {
          what: t("settings.networkAliases.resetCooldownError", { name: alias }),
          why: formatError(e) || t("common.unknownError"),
        })
      );
      return;
    }
    onChange();
  };

  const rows = sortedAliasReservations.map((reservation) => {
    let state = t("settings.networkAliases.active");
    if (reservation.peerKey.length === 0) {
      state = t("settings.networkAliases.onCooldown");
      if (Number(reservation.reservedUntil < Date.now() / 1000)) {
        state = t("settings.networkAliases.free");
      }
    }

    return (
      <tr key={reservation.id.toString()}>
        <TableCell truncate>
          <Link to={reservation.id.toString()}>{reservation.alias}</Link>
        </TableCell>
        <TableCell>{state}</TableCell>
        <MenuCell>
          {reservation.peerKey.length === 0 && (
            <MenuItem
              label={t("settings.networkAliases.resetCooldown")}
              onClick={() => void handleResetCooldown(reservation)}
            />
          )}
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
            <th>{t("settings.networkAliases.state")}</th>
            <th />
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </Table>
    </>
  );
};

const NetworkAliasReservationList: React.FC = () => {
  const { t } = useTranslation();
  useTitle(t("settings.network.title"));

  const { networkId } = useParams<"networkId">();
  const [{ loading, value, error }, listAliasReservations] = useCall(
    "network",
    "listAliasReservations",
    {
      args: [{ networkId: BigInt(networkId) }],
    }
  );

  if (loading) {
    return null;
  }
  return (
    <>
      <TableTitleBar
        label={t("settings.networkAliases.heading")}
        backLink={`/settings/networks/${networkId}`}
      />
      {error ? (
        <div className="thing_form">
          <InputError error={formatError(error) || t("settings.networkAliases.loadError")} />
        </div>
      ) : (
        <AliasReservationTable
          aliasReservations={value.aliasReservations}
          onChange={listAliasReservations}
        />
      )}
    </>
  );
};

export default NetworkAliasReservationList;
