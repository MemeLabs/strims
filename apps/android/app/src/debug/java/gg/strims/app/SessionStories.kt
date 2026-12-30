// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import gg.strims.app.session.Link
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworksState
import gg.strims.app.session.parseLink
import gg.strims.app.ui.InviteLinkDialog
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.Loading
import gg.strims.app.ui.PasteDialog
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.ToastHost
import gg.strims.app.ui.Toasts
import gg.strims.app.ui.UnlistedStreamDialog
import gg.strims.auth.v1.PairingToken
import gg.strims.auth.v1.ServerUserThing
import gg.strims.notification.v1.Notification.Status
import gg.strims.profile.v1.Profile
import kotlin.time.Duration.Companion.hours

internal val sessionStories: Map<String, @Composable () -> Unit> =
  mapOf(
    "signup" to { LandingPage { ProfileForm("Create profile", "Log in", {}, {}, newProfile = true) } },
    "login_advanced" to { Pairing(null) },
    "login_paired" to { Pairing(PairingToken(auth = ServerUserThing(), profile = Profile(name = "test_user"))) },
    "login_paste" to
      {
        Pairing(null)
        PasteDialog({}, {})
      },
    "invite_link" to
      {
        val link = parseLink("strims://next.strims.gg/invite/bhPfc3a9") as Link.Invite
        InviteLinkDialog(link, "test_user", NetworksState(), object : NetworkActions {}, null, {})
      },
    "stream_unlisted" to
      {
        Loading()
        UnlistedStreamDialog("Retro Games", {}, {})
      },
    "toasts" to
      {
        val scope = rememberCoroutineScope()
        val toasts =
          remember {
            Toasts(scope, timeout = 1.hours).apply {
              show(Phrase.Quote("Network joined"))
              show(null, Phrase.Quote("Profile saved"), Status.STATUS_SUCCESS)
              show(
                Phrase.Quote("Certificate expires soon"),
                Phrase.Quote("Test Network's certificate renews in 2 days."),
                Status.STATUS_WARNING,
              )
              show(Phrase.Quote("Stream failed"), Phrase.Quote("rpc error: no peers answered"), Status.STATUS_ERROR)
            }
          }
        ToastHost(toasts) {
          Loading()
          UnlistedStreamDialog("Retro Games", {}, {})
        }
      },
  )

@Composable
private fun Pairing(token: PairingToken?) = LandingPage {
  ProfileForm(
    "Log in",
    "Create profile",
    {},
    {},
    initialName = "test_user",
    initialServerAddress = "wss://next.strims.gg/api",
    initialPersist = true,
    initiallyAdvanced = true,
    pairingToken = token,
    onPairingToken = {},
  )
}
