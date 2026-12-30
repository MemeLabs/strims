// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { TFunction } from "i18next";
import { Base64 } from "js-base64";
import React, { useCallback, useContext, useMemo } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useInterval, useTitle } from "react-use";

import { MockStream } from "../../../apis/strims/debug/v1/debug.pb";
import {
  Button,
  ButtonSet,
  InputError,
  NetworkSelectInput,
  SelectInput,
  SelectOption,
  TextInput,
} from "../../../components/Form";
import {
  MenuCell,
  MenuItem,
  Table,
  TableCell,
  TableTitleBar,
} from "../../../components/Settings/Table";
import { useCall, useLazyCall } from "../../../contexts/FrontendApi";
import { NetworkContext } from "../../../contexts/Network";
import { certificateRoot } from "../../../lib/certificate";
import { formatError } from "../../../lib/rpcError";

const formatDuration = (t: TFunction, ms: number) => {
  if (ms === 0) {
    return t("settings.debug.noTimeout");
  }
  if (ms % 3600000 === 0) {
    return `${ms / 3600000} h`;
  }
  if (ms % 60000 === 0) {
    return `${ms / 60000} min`;
  }
  return `${ms / 1000} s`;
};

interface MockStreamTableItemProps {
  mockStream: MockStream;
  networkName: string;
  onStop: () => void;
}

const MockStreamTableItem = ({ mockStream, networkName, onStop }: MockStreamTableItemProps) => {
  const { t } = useTranslation();
  const [, stopMockStream] = useLazyCall("debug", "stopMockStream", { onComplete: onStop });

  const handleStop = useCallback(() => stopMockStream({ id: mockStream.id }), [mockStream]);

  const startedAt = new Date(Number(mockStream.startedAt / BigInt(1000000)));

  return (
    <tr>
      <TableCell>{mockStream.id.toString()}</TableCell>
      <TableCell truncate>{networkName}</TableCell>
      <TableCell>{mockStream.bitrateKbps} kbps</TableCell>
      <TableCell>{mockStream.segmentIntervalMs} ms</TableCell>
      <TableCell title={startedAt.toLocaleString()}>{startedAt.toLocaleTimeString()}</TableCell>
      <TableCell>{formatDuration(t, mockStream.timeoutMs)}</TableCell>
      <TableCell>{mockStream.segments.toString()}</TableCell>
      <TableCell title={mockStream.listingId?.value.toString()}>
        {mockStream.listingId ? t("common.yes") : t("common.no")}
      </TableCell>
      <MenuCell>
        <MenuItem label={t("settings.debug.stop")} onClick={handleStop} />
      </MenuCell>
    </tr>
  );
};

interface DebugMockStreamData {
  bitrateKbps: number;
  segmentIntervalMs: number;
  timeoutMs: SelectOption<number>;
  networkKey: string;
}

const DebugMockStream = () => {
  const { t } = useTranslation();
  useTitle(t("settings.debug.title"));

  const minutes = [1, 5, 10, 30].map((count) => ({
    value: count * 60000,
    label: t("settings.debug.minutes", { count }),
  }));
  const timeoutMsOptions = [
    ...minutes,
    { value: 3600000, label: t("settings.debug.hours", { count: 1 }) },
  ];

  const [mockStreamsRes, listMockStreams] = useCall("debug", "listMockStreams");
  useInterval(() => void listMockStreams(), 2000);

  const [startMockStreamRes, startMockStream] = useLazyCall("debug", "startMockStream", {
    onComplete: () => void listMockStreams(),
  });

  // Network names by base64 key.
  const networks = useContext(NetworkContext);
  const networkNames = useMemo(
    () =>
      new Map(
        networks?.items.map(({ network }): [string, string] => {
          const { key, subject } = certificateRoot(network.certificate);
          return [Base64.fromUint8Array(key), subject];
        })
      ),
    [networks?.items]
  );

  const { handleSubmit, control, formState } = useForm<DebugMockStreamData>({
    mode: "onBlur",
    defaultValues: {
      bitrateKbps: 6000,
      segmentIntervalMs: 1000,
      timeoutMs: timeoutMsOptions[0],
    },
  });

  const onSubmit = handleSubmit(async (data) => {
    try {
      await startMockStream({
        bitrateKbps: data.bitrateKbps,
        segmentIntervalMs: data.segmentIntervalMs,
        timeoutMs: data.timeoutMs.value,
        networkKey: Base64.toUint8Array(data.networkKey),
      });
    } catch {
      // The form shows startMockStreamRes.error.
    }
  });

  const rows = mockStreamsRes.value?.mockStreams.map((mockStream) => {
    const key = Base64.fromUint8Array(mockStream.networkKey);
    return (
      <MockStreamTableItem
        key={mockStream.id.toString()}
        mockStream={mockStream}
        networkName={networkNames.get(key) ?? key.substring(0, 8)}
        onStop={() => void listMockStreams()}
      />
    );
  });

  return (
    <>
      <TableTitleBar label={t("settings.debug.mockStream")} backLink="/settings/debug" />
      <form className="thing_form" onSubmit={onSubmit}>
        {startMockStreamRes.error && (
          <InputError
            error={formatError(startMockStreamRes.error) || t("settings.debug.startError")}
          />
        )}
        <TextInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("settings.debug.bitrateRequired"),
            },
            min: {
              value: 0,
              message: t("settings.debug.bitrateMin", { min: 0 }),
            },
            max: {
              value: 50000,
              message: t("settings.debug.bitrateMax", { max: 50000 }),
            },
          }}
          name="bitrateKbps"
          label={t("settings.debug.bitrateInput")}
          type="number"
        />
        <TextInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("settings.debug.intervalRequired"),
            },
            min: {
              value: 100,
              message: t("settings.debug.intervalMin", { min: 100 }),
            },
            max: {
              value: 10000,
              message: t("settings.debug.intervalMax", { max: 10000 }),
            },
          }}
          name="segmentIntervalMs"
          label={t("settings.debug.intervalInput")}
          type="number"
        />
        <SelectInput
          control={control}
          label={t("settings.debug.duration")}
          name="timeoutMs"
          options={timeoutMsOptions}
        />
        <NetworkSelectInput
          control={control}
          rules={{
            required: {
              value: true,
              message: t("settings.form.networkRequired"),
            },
          }}
          name="networkKey"
          label={t("settings.form.network")}
          placeholder={t("settings.form.networkPlaceholder")}
        />
        <ButtonSet>
          <Button disabled={formState.isSubmitting}>{t("settings.debug.startMockStream")}</Button>
        </ButtonSet>
      </form>
      {!!rows?.length && (
        <Table>
          <thead>
            <tr>
              <th>{t("settings.form.id")}</th>
              <th>{t("settings.form.network")}</th>
              <th>{t("settings.debug.bitrate")}</th>
              <th>{t("settings.debug.interval")}</th>
              <th>{t("settings.debug.started")}</th>
              <th>{t("settings.debug.timeout")}</th>
              <th>{t("settings.debug.segments")}</th>
              <th>{t("settings.debug.listed")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>{rows}</tbody>
        </Table>
      )}
    </>
  );
};

export default DebugMockStream;
