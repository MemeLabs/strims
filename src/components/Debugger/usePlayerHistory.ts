// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

import { RegisteredPlayer, registeredPlayers } from "../../lib/media/registry";
import { PlayerSample } from "./players";
import { HISTORY_LENGTH, SAMPLE_INTERVAL_MS } from "./useMetricsHistory";

// The page's players' stats, the latest HISTORY_LENGTH samples, oldest
// first, numbering players as it first sees them.
const playerSampler = () => {
  let samples: PlayerSample[] = [];
  const listeners = new Set<() => void>();
  const ids = new WeakMap<RegisteredPlayer, number>();
  let nextId = 1;

  const sample = () => {
    const players = registeredPlayers().map((player) => {
      let id = ids.get(player);
      if (id === undefined) {
        id = nextId++;
        ids.set(player, id);
      }
      return { id, stats: player.stats() };
    });
    samples = [...samples.slice(1 - HISTORY_LENGTH), { time: Date.now(), players }];
    listeners.forEach((listener) => listener());
  };

  return {
    // Samples now and every SAMPLE_INTERVAL_MS; answers a function that stops.
    start: () => {
      sample();
      const timer = setInterval(sample, SAMPLE_INTERVAL_MS);
      return () => clearInterval(timer);
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    snapshot: () => samples,
  };
};

// Samples the page's players while mounted. A sample renders only while
// `active`, so the debugger's other tabs don't render with each.
const usePlayerHistory = (active: boolean): PlayerSample[] => {
  const [sampler] = useState(playerSampler);
  useEffect(sampler.start, [sampler]);
  const subscribe = useCallback(
    (onChange: () => void) => (active ? sampler.subscribe(onChange) : () => undefined),
    [sampler, active]
  );
  return useSyncExternalStore(subscribe, sampler.snapshot);
};

export default usePlayerHistory;
