// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Readable, Writable } from "stream";

import { DBSchema, IDBPDatabase, openDB } from "idb";
import React, { ReactNode, createContext, useContext, useEffect, useMemo, useState } from "react";

import { FrontendClient } from "../apis/client";
import {
  ISignInRequest,
  ISignUpRequest,
  LinkedProfile,
  LinkedProfile_CredentialsCase,
} from "../apis/strims/auth/v1/auth.pb";
import { Profile } from "../apis/strims/profile/v1/profile.pb";
import { Provider as ApiProvider } from "../contexts/FrontendApi";
import { useStableCallbacks } from "../hooks/useStableCallback";
import type { FeedOpener } from "../lib/media/feed";

const API_TIMEOUT = 60 * 1000 * 1000;

export interface ClientConstructor<T> {
  new (w: Writable, r: Readable): T;
}

export interface Conn {
  client<T>(C: ClientConstructor<T>): Promise<T>;
  close(): void;
  /** Feeds players straight from the node's swarm, on a node in the page. */
  readonly feeds?: FeedOpener;
  /**
   * Resolves once a newer version of the program, in another page, has
   * taken the store of the node in the page, which has stopped.
   */
  readonly outdated?: Promise<void>;
}

export interface APIDialer {
  local(): Conn;
  remote(address: string): Conn;
}

export interface State {
  linkedProfiles: LinkedProfile[];
  profile: Profile;
  loading: boolean;
  serverAddress?: string;
  provisionalClient?: Promise<FrontendClient>;
  conn?: Conn;
  client?: FrontendClient;
  error?: Error;
  /** A newer version of the program, in another page, stopped the node (`Conn.outdated`). */
  outdated?: boolean;
}

export interface Ops {
  /** Resolves to the profile it stored, or null when the sign-up failed (`error`). */
  createProfile: (serverAddress: string, req: ISignUpRequest) => Promise<LinkedProfile | null>;
  /** Resolves to whether the sign-in succeeded; a failure sets `error`. */
  signIn: (serverAddress: string, req: ISignInRequest) => Promise<boolean>;
  /** Reads the stored linked profiles again, those another tab added included. */
  loadLinkedProfiles: () => Promise<LinkedProfile[]>;
}

const initialState: State = {
  linkedProfiles: [],
  profile: null,
  loading: true,
};

export const SessionContext = createContext<[State, Ops]>(null);

interface ProviderProps {
  apiDialer: APIDialer;
  children: ReactNode;
}

interface LinkedProfilesDBSchema extends DBSchema {
  "data": {
    key: string;
    value: Uint8Array;
  };
  "sequence": {
    key: string;
    value: string;
  };
}

class LinkedProfilesDB {
  private db: Promise<IDBPDatabase<LinkedProfilesDBSchema>>;

  constructor() {
    this.db = openDB<LinkedProfilesDBSchema>("linkedProfiles", 1, {
      upgrade: (db) => {
        db.createObjectStore("data");
        db.createObjectStore("sequence");
      },
    });
  }

  async nextId(): Promise<bigint> {
    const db = await this.db;
    const tx = db.transaction("sequence", "readwrite");
    const value = BigInt((await tx.objectStore("sequence").get("id")) || "1");
    await tx.objectStore("sequence").put((value + BigInt(1)).toString(), "id");
    tx.commit();
    return value;
  }

  async getAll(): Promise<LinkedProfile[]> {
    const db = await this.db;
    const bs = await db.getAll("data");
    return bs.map((b) => LinkedProfile.decode(b));
  }

  async put(profile: LinkedProfile): Promise<void> {
    const db = await this.db;
    await db.put("data", LinkedProfile.encode(profile).finish().slice(), profile.id.toString());
  }
}

export const Provider: React.FC<ProviderProps> = ({ apiDialer, children }) => {
  const [state, setState] = useState<State>(initialState);
  const [db] = useState(() => new LinkedProfilesDB());

  useEffect(() => () => state.conn?.close(), [state.conn]);
  useEffect(() => {
    let current = true;
    void state.conn?.outdated?.then(() => {
      if (current) setState((prev) => ({ ...prev, outdated: true }));
    });
    return () => {
      current = false;
    };
  }, [state.conn]);
  useEffect(() => void createClient(), []);

  // TODO: init state from... default? current? profile

  const createClient = async (serverAddress: string = "") => {
    if (state.serverAddress === serverAddress) {
      return await state.provisionalClient;
    }

    const conn = serverAddress ? apiDialer.remote(serverAddress) : apiDialer.local();
    const provisionalClient = conn.client(FrontendClient);
    setState((prev) => ({
      ...prev,
      serverAddress,
      provisionalClient,
      conn,
    }));

    return await provisionalClient;
  };

  const mergeProfiles = (...profiles: LinkedProfile[]) => {
    setState((prev) => ({
      ...prev,
      linkedProfiles: [
        ...prev.linkedProfiles.filter((a) => !profiles.some((b) => a.id === b.id)),
        ...profiles,
      ],
    }));
  };

  useEffect(() => {
    void db.getAll().then((profiles) => {
      mergeProfiles(...profiles);
      setState((prev) => ({ ...prev, loading: false }));
    });
  }, []);

  const createProfile = async (serverAddress: string, req: ISignUpRequest) => {
    setState((prev) => ({
      ...prev,
      loading: true,
      error: null,
    }));

    const client = await createClient(serverAddress);
    const res = await client.auth.signUp(req, { timeout: API_TIMEOUT }).catch((error: Error) => {
      setState((prev) => ({
        ...prev,
        loading: false,
        error,
      }));
    });
    if (!res) return null;

    const profile = new LinkedProfile({
      ...res.linkedProfile,
      id: await db.nextId(),
      serverAddress,
    });
    await db.put(profile);
    mergeProfiles(profile);

    setState((prev) => ({
      ...prev,
      loading: false,
      profile: res.profile,
      client,
    }));
    return profile;
  };

  const signIn = async (serverAddress: string, req: ISignInRequest) => {
    setState((prev) => ({
      ...prev,
      loading: true,
      error: null,
    }));

    const client = await createClient(serverAddress);
    const res = await client.auth.signIn(req, { timeout: API_TIMEOUT }).catch((error: Error) => {
      setState((prev) => ({
        ...prev,
        loading: false,
        error,
      }));
    });
    if (!res) return false;

    const prev = (await db.getAll()).find(
      (p) => p.name === res.linkedProfile.name && p.serverAddress === serverAddress
    );

    if (!prev || res.linkedProfile.credentials.case !== LinkedProfile_CredentialsCase.NOT_SET) {
      const profile = new LinkedProfile({
        ...res.linkedProfile,
        id: prev ? prev.id : await db.nextId(),
        serverAddress,
      });
      await db.put(profile);
      mergeProfiles(profile);
    }

    setState((prev) => ({
      ...prev,
      loading: false,
      profile: res.profile,
      client,
    }));
    return true;
  };

  const loadLinkedProfiles = async () => {
    const profiles = await db.getAll();
    mergeProfiles(...profiles);
    return profiles;
  };

  const actions = useStableCallbacks({ createProfile, signIn, loadLinkedProfiles });
  const value = useMemo<[State, Ops]>(() => [state, actions], [state]);

  return (
    <SessionContext.Provider value={value}>
      <ApiProvider value={state.client}>{children}</ApiProvider>
    </SessionContext.Provider>
  );
};

Provider.displayName = "Session.Provider";

export const useSession = () => useContext(SessionContext);
