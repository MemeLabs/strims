// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React from "react";

import { OutdatedGate } from "../../../components/OutdatedNotice";
import { SessionProvider, Story } from "../../storybook";

// The gate around the app, in a session whose node a newer version in
// another tab stopped or not. The notice fills the viewport (position:
// fixed): the story's frame.
const GateStory: React.FC<{ outdated: boolean }> = ({ outdated }) => (
  <SessionProvider outdated={outdated}>
    <OutdatedGate>
      <p className="storybook__message">the app behind the gate</p>
    </OutdatedGate>
  </SessionProvider>
);

const stories: Story[] = [
  {
    name: "Outdated",
    component: () => <GateStory outdated />,
  },
  {
    name: "Current",
    component: () => <GateStory outdated={false} />,
  },
];

export default stories;
