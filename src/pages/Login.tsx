// Copyright 2022 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { Base64 } from "js-base64";
import qs from "qs";
import React, { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { FiUser } from "react-icons/fi";
import { Navigate } from "react-router";
import { useTitle } from "react-use";

import {
  LinkedProfile,
  LinkedProfile_CredentialsCase,
  PairingToken,
} from "../apis/strims/auth/v1/auth.pb";
import { ButtonSet } from "../components/Form";
import InternalLink from "../components/InternalLink";
import ProfileForm, { ProfileFormValues } from "../components/Landing/ProfileForm";
import LandingPageLayout from "../components/LandingPageLayout";
import LoadingPlaceholder from "../components/LoadingPlaceholder";
import { useSession } from "../contexts/Session";
import useNextQuery from "../hooks/useNextQuery";
import useReady from "../hooks/useReady";
import { formatError } from "../lib/rpcError";

interface LinkedProfileListItemProps {
  profile: LinkedProfile;
  onClick: (profile: LinkedProfile) => void;
}

const LinkedProfileListItem: React.FC<LinkedProfileListItemProps> = ({ profile, onClick }) => {
  let address = null;
  if (profile.serverAddress) {
    const url = new URL(profile.serverAddress);
    address = <span className="login_profile_list__subtext">{url.hostname}</span>;
  }

  return (
    <div
      className="login_profile_list__item"
      key={profile.id.toString()}
      onClick={() => onClick(profile)}
    >
      <FiUser className="login_profile_list__icon" />
      <span className="login_profile_list__label">
        <span className="login_profile_list__text">{profile.name}</span>
        {address}
      </span>
    </div>
  );
};

interface LoginPageProps {
  newLogin?: boolean;
}

const LoginPage: React.FC<LoginPageProps> = ({ newLogin }) => {
  const { t } = useTranslation();
  useTitle(t("landing.login.title"));

  const [selectedProfile, setSelectedProfile] = React.useState<LinkedProfile | null>(null);
  const [session, sessionOps] = useSession();
  const next = useNextQuery();

  useEffect(() => setSelectedProfile(newLogin ? new LinkedProfile() : null), [newLogin]);

  useReady(() => {
    const { credentials } = selectedProfile;
    switch (credentials.case) {
      case LinkedProfile_CredentialsCase.UNENCRYPTED:
        // TODO
        break;
      case LinkedProfile_CredentialsCase.PASSWORD:
        // TODO
        break;
      case LinkedProfile_CredentialsCase.TOKEN:
        void sessionOps.signIn(selectedProfile.serverAddress, {
          credentials: { token: credentials.token },
        });
        break;
      case LinkedProfile_CredentialsCase.KEY:
        void sessionOps.signIn(selectedProfile.serverAddress, {
          credentials: { key: credentials.key },
        });
        break;
    }
  }, [selectedProfile]);

  if (session.loading) {
    return <LoadingPlaceholder />;
  }
  if (session.profile) {
    return <Navigate to={next ?? "/"} />;
  }

  if (!selectedProfile && session.linkedProfiles.length) {
    return (
      <LandingPageLayout>
        <div className="login_profile_list">
          {session.linkedProfiles.map((profile) => (
            <LinkedProfileListItem
              key={profile.id.toString()}
              profile={profile}
              onClick={setSelectedProfile}
            />
          ))}
          <ButtonSet>
            <InternalLink to={`/signup${qs.stringify({ next }, { addQueryPrefix: true })}`}>
              {t("landing.createProfile")}
            </InternalLink>
            <InternalLink to={`/login/new${qs.stringify({ next }, { addQueryPrefix: true })}`}>
              {t("landing.newLogin")}
            </InternalLink>
          </ButtonSet>
        </div>
      </LandingPageLayout>
    );
  }

  const handleSubmit = (values: ProfileFormValues) => {
    const pairingToken = values.pairingTokenString
      ? PairingToken.decode(Base64.toUint8Array(values.pairingTokenString))
      : undefined;
    void sessionOps.signIn(values.serverAddress, {
      credentials: {
        password: {
          name: values.name,
          password: values.password,
          persistLogin: values.persistLogin,
          pairingToken,
        },
      },
    });
  };

  return (
    <LandingPageLayout>
      <ProfileForm
        onSubmit={handleSubmit}
        error={formatError(session.error)}
        secondaryUri={`/signup${qs.stringify({ next }, { addQueryPrefix: true })}`}
        secondaryLabel={t("landing.createProfile")}
        submitLabel={t("landing.logIn")}
        defaultValues={{
          name: selectedProfile?.name,
          serverAddress: selectedProfile?.serverAddress,
        }}
        enablePairing
      />
    </LandingPageLayout>
  );
};

export default LoginPage;
