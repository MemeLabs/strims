// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { LowLatencyStats } from "./lowlatency/player";
import type { PlayerStats } from "./units";

/** A player's stats, by its kind. */
export type AnyPlayerStats = PlayerStats | LowLatencyStats;

/** A player on the page. */
export interface RegisteredPlayer {
  stats(): AnyPlayerStats;
}

/** The page's players, for the debugger, the harnesses and the console. */
interface Registry {
  __strims_players__?: RegisteredPlayer[];
}

export const registerPlayer = (player: RegisteredPlayer): void => {
  ((window as Registry).__strims_players__ ??= []).push(player);
};

export const unregisterPlayer = (player: RegisteredPlayer): void => {
  const players = (window as Registry).__strims_players__ ?? [];
  if (players.includes(player)) players.splice(players.indexOf(player), 1);
};

// The page's players, oldest first.
export const registeredPlayers = (): readonly RegisteredPlayer[] =>
  (window as Registry).__strims_players__ ?? [];
