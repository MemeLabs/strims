// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import clsx from "clsx";
import React from "react";

import { PlayerKind } from "../../lib/media/players";
import type { AnyPlayerStats } from "../../lib/media/registry";
import { SeriesGraph, formatValue, useGraphSize } from "./ActivityChart";
import { Branch, CopyJson } from "./Snapshot";
import {
  PlayerSample,
  bufferedAhead,
  playbackRate,
  playerGauges,
  playerLabel,
  playerRates,
  playerTimeDomain,
  recentRate,
} from "./players";
import { HISTORY_SECONDS } from "./useMetricsHistory";

const NONE = "-";

const sec = (s: number | null) => (s === null ? NONE : `${s.toFixed(2)} s`);

const ms = (ms: number | null) => (ms === null ? NONE : `${Math.round(ms)} ms`);

const quantiles = ({ p50, p95 }: { p50: number | null; p95: number | null }) =>
  `${ms(p50)} p50, ${ms(p95)} p95`;

// The player's internals, a line each.
const summary = (id: number, s: AnyPlayerStats, history: PlayerSample[]): [string, string][] => {
  const bitrate = recentRate(history, id, (x) => x.bytes * 8);
  const rows: [string, string][] = [
    [
      "player",
      s.kind === PlayerKind.Units
        ? s.mode
          ? `baseline, MediaSource in the ${s.mode}`
          : "baseline, no MediaSource"
        : `lowlatency, ${s.renderer ?? "no"} renderer, ${s.clock} clock${s.silent ? ", silent" : ""}`,
    ],
    ["codecs", [s.codecs.video, s.codecs.audio].filter(Boolean).join(", ") || NONE],
    ["resolution", s.width && s.height ? `${s.width}×${s.height}` : NONE],
    ["playout delay", `${sec(s.lag)}, target ${sec(s.target)}, jitter ${sec(s.jitter)}`],
    ["publish lag", ms(s.publishLag)],
    s.kind === PlayerKind.Units
      ? ["buffer", `${sec(bufferedAhead(s))} ahead`]
      : ["audio queued", ms(s.audioQueued)],
    ["bitrate", bitrate === null ? NONE : `${formatValue(bitrate)}b/s`],
    ["stalls", `${s.stalls}, ${s.stallTime.toFixed(1)} s`],
    s.kind === PlayerKind.Units
      ? ["seeks", `${s.seeks}, ${s.stallSeeks} ending stalls, ${s.holeJumps} over holes`]
      : ["skips", `${s.skips}`],
    s.kind === PlayerKind.Units
      ? ["frames", `${s.droppedFrames ?? NONE} dropped of ${s.totalFrames ?? NONE}`]
      : [
          "frames",
          `${s.framesRendered} rendered, ${s.framesDropped} dropped, ${s.framesSkipped} skipped, ${s.windowDropped} dropped by the window`,
        ],
    ["playback rate", `${playbackRate(s)}`],
    ["received", `${s.messages} messages, ${formatValue(s.bytes)}B, ${s.dropped} dropped`],
    [
      "stream",
      `${s.gaps} gaps, ${s.discontinuities} discontinuities, ${s.timelineRestarts} timeline restarts, ${s.outages} outages`,
    ],
    ["restarts", `${s.restarts}`],
    ["joined", s.joined ? `in ${sec(s.joinTime)}` : "no"],
  ];
  if (s.kind === PlayerKind.LowLatency) {
    rows.push(
      ["decode", `${ms(s.decodeMs)} p50, ${s.decoderErrors} errors`],
      ["a/v offset", quantiles(s.avOffset)],
      ["render late", quantiles(s.renderLate)],
      ["present delay", quantiles(s.presentDelay)],
      [
        "frame intervals",
        `${quantiles(s.frameIntervals)}, max ${ms(s.frameIntervals.max)}, ${s.frameIntervals.long} long`,
      ],
      ["audio underruns", `${s.audioUnderruns}`],
      ["worker busy", `${Math.round(s.busy * 100)}%`]
    );
  }
  if (s.ended) {
    rows.push(["ended", "yes"]);
  }
  if (s.error) {
    rows.push(["error", s.error]);
  }
  return rows;
};

interface PlayerSummaryProps {
  id: number;
  stats: AnyPlayerStats;
  history: PlayerSample[];
}

const PlayerSummary: React.FC<PlayerSummaryProps> = ({ id, stats, history }) => (
  <div className="debugger_player">
    <table className="debugger_table debugger_table--rows">
      <caption>{playerLabel(id, stats)}</caption>
      <tbody>
        {summary(id, stats, history).map(([name, value]) => (
          <tr key={name} className={clsx({ "debugger_player__error": name === "error" })}>
            <th>{name}</th>
            <td>{value}</td>
          </tr>
        ))}
      </tbody>
    </table>
    <div className="debugger_snapshot">
      <Branch name="stats" value={stats} />
    </div>
  </div>
);

interface PlayerChartProps {
  history: PlayerSample[];
}

// The page's players: each one's internals now, newest first, and their
// history.
const Players: React.FC<PlayerChartProps> = ({ history }) => {
  const size = useGraphSize(60);
  if (!history.some(({ players }) => players.length)) {
    return <div className="debugger__status">no players on the page</div>;
  }
  const domain = playerTimeDomain(history, HISTORY_SECONDS);
  const players = history[history.length - 1].players;
  const ahead = playerGauges(history, bufferedAhead);

  return (
    <div>
      <div className="debugger_snapshot">
        <CopyJson value={() => history} />
      </div>
      {players.length === 0 && <div className="debugger__status">no players on the page now</div>}
      {[...players].reverse().map(({ id, stats }) => (
        <PlayerSummary key={id} id={id} stats={stats} history={history} />
      ))}
      <SeriesGraph
        label="playout delay s"
        series={[
          ...playerGauges(history, (s) => s.lag, "lag"),
          ...playerGauges(history, (s) => s.target, "target"),
        ]}
        domain={domain}
        {...size}
      />
      {ahead.length > 0 && (
        <SeriesGraph label="buffer ahead s" series={ahead} domain={domain} {...size} />
      )}
      <SeriesGraph
        label="bitrate b/s"
        series={playerRates(history, (s) => s.bytes * 8)}
        domain={domain}
        {...size}
      />
      <SeriesGraph
        label="publish lag ms"
        series={playerGauges(history, (s) => s.publishLag)}
        domain={domain}
        {...size}
      />
      <SeriesGraph
        label="stall time s"
        series={playerGauges(history, (s) => s.stallTime)}
        domain={domain}
        {...size}
      />
      <SeriesGraph
        label="dropped frames/s"
        series={playerRates(history, (s) => s.droppedFrames)}
        domain={domain}
        {...size}
      />
      <SeriesGraph
        label="playback rate"
        series={playerGauges(history, playbackRate)}
        domain={domain}
        {...size}
      />
    </div>
  );
};

// Renders again only for a new sample, not the debugger's metrics.
export const PlayerChart = React.memo(Players);
