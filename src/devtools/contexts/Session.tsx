// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import React, { ReactNode, useMemo } from "react";

import { ISignInRequest, ISignUpRequest } from "../../apis/strims/auth/v1/auth.pb";
import { Profile } from "../../apis/strims/profile/v1/profile.pb";
import { Key } from "../../apis/strims/type/key.pb";
import { Ops, SessionContext, State } from "../../contexts/Session";

export interface SessionProviderProps {
  children: ReactNode;
  /** A newer version of the program, in another page, stopped the node. */
  outdated?: boolean;
}

const state: State = {
  linkedProfiles: [],
  profile: new Profile({
    key: new Key(),
  }),
  loading: false,
};

const createProfile = (serverAddress: string, req: ISignUpRequest) => Promise.resolve(null);
const signIn = (serverAddress: string, req: ISignInRequest) => Promise.resolve(true);
const loadLinkedProfiles = () => Promise.resolve([]);

export const SessionProvider: React.FC<SessionProviderProps> = ({ children, outdated }) => {
  const value = useMemo<[State, Ops]>(
    () => [
      { ...state, outdated },
      { createProfile, signIn, loadLinkedProfiles },
    ],
    [outdated]
  );
  return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>;
};
