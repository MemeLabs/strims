// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import "../../../../components/Debugger/Debugger.scss";

import React, { useMemo, useRef } from "react";

import { PlayerChart } from "../../../../components/Debugger/PlayerChart";
import Portlet from "../../../../components/Debugger/Portlet";
import { Story } from "../../../storybook";
import { PlayerHistoryOptions, playerHistory } from "./players";
import { PortletPlacement, usePortletPlacement } from "./portlet";

const LARGE: PortletPlacement = { width: 720, height: 700 };

// The chart sizes itself by the portlet it's in.
const ChartStory: React.FC<{
  placement?: PortletPlacement;
  players?: PlayerHistoryOptions;
}> = ({ placement = LARGE, players }) => {
  const ref = useRef<HTMLDivElement>(null);
  usePortletPlacement(() => ref.current, placement);
  const history = useMemo(() => playerHistory(players), []);
  return (
    <Portlet isOpen onClose={() => undefined}>
      <div ref={ref}>
        <PlayerChart history={history} />
      </div>
    </Portlet>
  );
};

const stories: Story[] = [
  {
    name: "Two players",
    component: () => <ChartStory />,
  },
  {
    name: "Two players small",
    component: () => <ChartStory placement={{}} />,
  },
  {
    name: "Baseline",
    component: () => <ChartStory players={{ lowLatencyFrom: null }} />,
  },
  {
    name: "Few samples",
    component: () => <ChartStory players={{ count: 3, lowLatencyFrom: 1 }} />,
  },
  {
    name: "Error",
    component: () => (
      <ChartStory
        players={{
          lowLatencyFrom: null,
          error: "the player restarted 3 times in 60 s: the player worker failed",
        }}
      />
    ),
  },
  {
    name: "No players",
    component: () => <ChartStory players={{ count: 0 }} />,
  },
];

export default stories;
