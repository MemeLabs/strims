// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.offset
import androidx.compose.ui.unit.sp
import gg.strims.app.BuildConfig
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.auth.v1.LinkedProfile
import java.net.URI

@Composable
fun LandingPage(content: @Composable ColumnScope.() -> Unit) {
  Column(
    Modifier.fillMaxSize()
      .background(Colors.landingForm)
      .navigationBarsPadding()
      .imePadding()
      .verticalScroll(rememberScrollState())
  ) {
    Column(
      Modifier.fillMaxWidth()
        .background(Colors.landingHeader)
        .statusBarsPadding()
        .height(264.dp)
        .padding(32.dp),
      Arrangement.Center,
      Alignment.CenterHorizontally,
    ) {
      Text("strims@home", Modifier.padding(vertical = 1.6.dp), 35.2.sp, Colors.landingTitle)
      Text(tr(R.string.landing_tagline), Modifier.padding(vertical = 1.6.dp), color = Colors.landingTagline)
      Text("v${BuildConfig.VERSION_NAME}", Modifier.padding(top = 8.dp), 12.8.sp, Colors.landingRevision)
    }
    Column(
      Modifier.fillMaxWidth()
        .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
        .padding(32.dp),
      content = content,
    )
  }
}

data class ProfileFormValues(
  val name: String,
  val password: String,
  val serverAddress: String,
  val persistLogin: Boolean,
)

private val validName = Regex("[A-Za-z0-9_]{3,20}")

private fun nameError(v: String): Phrase? =
  if (v.isEmpty()) Phrase(R.string.common_nameRequired)
  else if (!validName.matches(v)) Phrase(R.string.common_nameInvalid) else null

private fun addressError(v: String): Phrase? {
  // Empty is this device's own node.
  if (v.isEmpty()) return null
  val uri = runCatching { URI(v) }.getOrNull()
  return if (uri?.host != null && uri.scheme in setOf("ws", "wss")) null else Phrase(R.string.landing_urlInvalid)
}

@Composable
fun ProfileForm(
  submitLabel: String,
  secondaryLabel: String,
  onSecondary: () -> Unit,
  onSubmit: (ProfileFormValues) -> Unit,
  error: Phrase? = null,
  initialName: String = "",
  initialServerAddress: String = "",
  initialPersist: Boolean = false,
  initiallySubmitted: Boolean = false,
) {
  var name by rememberSaveable { mutableStateOf(initialName) }
  var password by remember { mutableStateOf("") }
  var address by rememberSaveable { mutableStateOf(initialServerAddress) }
  var persist by rememberSaveable { mutableStateOf(initialPersist) }
  var advanced by rememberSaveable { mutableStateOf(false) }
  var submitted by rememberSaveable { mutableStateOf(initiallySubmitted) }

  val focus = LocalFocusManager.current
  val addressFocus = remember { FocusRequester() }
  val submit = {
    submitted = true
    if (addressError(address) != null) advanced = true
    if (nameError(name) == null && password.isNotEmpty() && addressError(address) == null) {
      focus.clearFocus()
      onSubmit(ProfileFormValues(name, password, address, persist))
    }
  }

  Column(Modifier.padding(top = 10.dp), Arrangement.spacedBy(10.dp)) {
    if (error != null) InputError(error)
    TextInput(
      tr(R.string.landing_profileName),
      name,
      { name = it },
      tr(R.string.landing_profileNamePlaceholder),
      if (submitted) nameError(name) else null,
      required = true,
    )
    TextInput(
      tr(R.string.landing_password),
      password,
      { password = it },
      tr(R.string.landing_passwordPlaceholder),
      if (submitted && password.isEmpty()) Phrase(R.string.landing_passwordRequired) else null,
      required = true,
      keyboard = KeyboardType.Password,
      // The toggle between the two takes focus too, and would close the keyboard.
      onNext = addressFocus::requestFocus,
      onDone = if (advanced) null else submit,
    )
    val accordion =
      if (advanced) {
        Modifier.outset(10.dp)
          .clip(RoundedCornerShape(3.2.dp))
          .background(Colors.accordion)
          .border(1.dp, Colors.accordion, RoundedCornerShape(3.2.dp))
          .padding(horizontal = 10.dp, vertical = 15.dp)
      } else {
        Modifier
      }
    Column(accordion, Arrangement.spacedBy(10.dp)) {
      ToggleInput(tr(R.string.landing_advanced), advanced) { advanced = it }
      if (advanced) {
        TextInput(
          tr(R.string.landing_serverAddress),
          address,
          { address = it },
          "wss://next.strims.gg",
          if (submitted) addressError(address) else null,
          keyboard = KeyboardType.Uri,
          modifier = Modifier.focusRequester(addressFocus),
          onDone = submit,
        )
        ToggleInput(tr(R.string.landing_stayLoggedIn), persist) { persist = it }
      }
    }
    ButtonSet {
      Link(secondaryLabel, onSecondary)
      PrimaryButton(submitLabel, submit)
    }
  }
}

/** Widens the content by [by] on both sides, into its parent's padding. */
private fun Modifier.outset(by: Dp) = layout { measurable, constraints ->
  val dx = by.roundToPx()
  val placeable = measurable.measure(constraints.offset(horizontal = 2 * dx))
  layout(placeable.width - 2 * dx, placeable.height) { placeable.place(-dx, 0) }
}

@Composable
fun LinkedProfileList(
  profiles: List<LinkedProfile>,
  onSelect: (LinkedProfile) -> Unit,
  onCreate: () -> Unit,
  onNewLogin: () -> Unit,
) {
  val shape = RoundedCornerShape(8.dp)
  Column(Modifier.padding(top = 12.dp), Arrangement.spacedBy(12.dp)) {
    for (profile in profiles) {
      Row(
        Modifier.fillMaxWidth()
          .clip(shape)
          .background(Colors.landingProfile)
          .border(1.dp, Colors.landingProfileBorder, shape)
          .clickable { onSelect(profile) }
          .padding(17.dp),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
      ) {
        Icon(Icons.user, Modifier.size(20.8.dp), Colors.landingProfileText)
        Column {
          Text(profile.name, color = Colors.landingProfileText)
          val host = runCatching { URI(profile.server_address).host }.getOrNull()
          if (host != null) Text(host, size = 12.8.sp, color = Colors.landingProfileDetail)
        }
      }
    }
    ButtonSet {
      Link(tr(R.string.landing_createProfile), onCreate)
      Link(tr(R.string.landing_newLogin), onNewLogin)
    }
  }
}

@Composable
fun Loading() =
  Box(Modifier.fillMaxSize().background(Colors.layoutBody), Alignment.Center) { Text(tr(R.string.common_loading)) }
