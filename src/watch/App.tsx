// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React, { Suspense, useCallback, useState } from "react";
import { useHotkeys } from "react-hotkeys-hook";
import { useTranslation } from "react-i18next";
import { BrowserRouter, Route, Routes } from "react-router";

import Debugger from "../components/Debugger";
import { useClient } from "../contexts/FrontendApi";
import { APIDialer, Provider as SessionProvider, useSession } from "../contexts/Session";
import { Provider as ThemeProvider } from "../contexts/Theme";
import { globalHotkeyOptions } from "../lib/hotkeys";
import PlayerPage from "./Player";
import Status from "./Status";
import Tiles from "./Tiles";
import { BootstrapListingsProvider } from "./listings";
import { useAnonymousSession } from "./session";

// The node in the page signs in as the page loads, so a stream opened from
// the tiles starts without waiting on it.
const WatchRoutes: React.FC = () => {
  const session = useAnonymousSession();
  const [{ outdated }] = useSession();
  const { t } = useTranslation();
  if (outdated) {
    // A newer version of the program, in another tab, stopped the node.
    const reload = () => window.location.reload();
    return (
      <Status
        message={t("outdated.message")}
        action={{ label: t("outdated.reload"), onClick: reload }}
      />
    );
  }
  return (
    <Routes>
      <Route index element={<Tiles />} />
      <Route path=":networkKey" element={<PlayerPage session={session} />} />
    </Routes>
  );
};

// The node's debugger, toggled with alt+m once the page's node has signed in.
const WatchDebugger: React.FC = () => {
  const client = useClient();
  const [isOpen, setIsOpen] = useState(false);
  useHotkeys("alt+m", () => setIsOpen((open) => !open), globalHotkeyOptions);
  const handleClose = useCallback(() => setIsOpen(false), []);
  if (!isOpen || !client) return null;
  return (
    <ThemeProvider>
      <Debugger isOpen onClose={handleClose} />
    </ThemeProvider>
  );
};

interface AppProps {
  apiDialer: APIDialer;
}

const App: React.FC<AppProps> = ({ apiDialer }) => (
  <BrowserRouter basename="/watch">
    <SessionProvider apiDialer={apiDialer}>
      <BootstrapListingsProvider>
        <div className="watch theme theme--dark">
          <Suspense fallback={<Status />}>
            <WatchRoutes />
          </Suspense>
          <WatchDebugger />
        </div>
      </BootstrapListingsProvider>
    </SessionProvider>
  </BrowserRouter>
);

export default App;
