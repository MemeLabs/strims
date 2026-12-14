// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { useEffect, useState } from "react";

import { RegisteredPlayer, registeredPlayers } from "../../lib/media/registry";
import { PlayerSample } from "./players";
import { HISTORY_LENGTH, SAMPLE_INTERVAL_MS } from "./useMetricsHistory";

// Samples the page's players' stats while mounted, the latest
// HISTORY_LENGTH, oldest first. Players are numbered as they're first seen.
const usePlayerHistory = (): PlayerSample[] => {
  const [history, setHistory] = useState<PlayerSample[]>([]);

  useEffect(() => {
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
      setHistory((prev) => [...prev.slice(1 - HISTORY_LENGTH), { time: Date.now(), players }]);
    };
    sample();
    const timer = setInterval(sample, SAMPLE_INTERVAL_MS);
    return () => clearInterval(timer);
  }, []);

  return history;
};

export default usePlayerHistory;
