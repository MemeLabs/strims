// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil3.compose.AsyncImage
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.session.Invite
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworksState
import gg.strims.app.session.host
import gg.strims.type.Image
import java.io.IOException
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.launch

sealed interface AddNetworkPage {
  data object Create : AddNetworkPage

  data object Code : AddNetworkPage

  data class Accept(val invite: Invite) : AddNetworkPage
}

private val validName = Regex("[A-Za-z0-9_]{3,20}")

/** Creates a network, or joins one by an invite string, then selects it. */
@Composable
fun AddNetworkDialog(
  profileName: String,
  networks: NetworksState,
  actions: NetworkActions,
  onClose: () -> Unit,
  initialPage: AddNetworkPage = AddNetworkPage.Create,
) {
  var page by remember { mutableStateOf(initialPage) }
  var error by remember { mutableStateOf<Phrase?>(null) }
  var busy by remember { mutableStateOf(false) }
  val scope = rememberCoroutineScope()
  val open = { next: AddNetworkPage ->
    error = null
    page = next
  }
  val submit = { f: suspend () -> Long ->
    if (!busy) {
      busy = true
      error = null
      scope.launch {
        try {
          actions.select(f())
          onClose()
        } catch (_: TimeoutCancellationException) {
          error = Phrase(R.string.common_noAnswer)
        } catch (e: IOException) {
          error = e.phrase(R.string.addNetwork_failed)
        } finally {
          busy = false
        }
      }
    }
  }
  Dialog(
    onDismissRequest = { if (page == initialPage) onClose() else open(AddNetworkPage.Create) },
    DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
  ) {
    Box(
      Modifier.fillMaxSize().clickable(null, null, onClick = onClose).safeDrawingPadding().padding(10.dp),
      Alignment.Center,
    ) {
      val shape = RoundedCornerShape(10.dp)
      Box(
        Modifier.widthIn(max = 400.dp)
          .shadow(8.dp, shape)
          .background(Colors.modal, shape)
          .clickable(null, null) {}
          .verticalScroll(rememberScrollState())
      ) {
        Column(Modifier.fillMaxWidth().padding(20.dp), horizontalAlignment = Alignment.CenterHorizontally) {
          when (val p = page) {
            AddNetworkPage.Create ->
              CreateForm(profileName, busy, error, onInvite = { open(AddNetworkPage.Code) }) { name, icon ->
                submit { actions.create(name, icon) }
              }
            AddNetworkPage.Code ->
              CodeForm { invite ->
                val joined = networks.networks.values.find { it.key == invite.networkKey }
                if (joined == null) {
                  open(AddNetworkPage.Accept(invite))
                } else {
                  actions.select(joined.id)
                  onClose()
                }
              }
            is AddNetworkPage.Accept -> AcceptForm(p.invite, profileName, busy, error, submit, actions, onClose)
          }
        }
        Icon(
          Icons.close,
          Modifier.align(Alignment.TopEnd)
            .clickable(role = Role.Button, onClick = onClose)
            .describedAs(R.string.common_close)
            .padding(10.dp)
            .size(24.dp),
          Colors.modalDetail,
        )
      }
    }
  }
}

@Composable
private fun Heading(title: String, description: String) {
  Text(title, Modifier.padding(horizontal = 24.dp, vertical = 5.dp), 19.2.sp, align = TextAlign.Center)
  Text(description, size = 14.4.sp, color = Colors.modalDescription, align = TextAlign.Center)
}

@Composable
private fun CreateForm(
  profileName: String,
  busy: Boolean,
  error: Phrase?,
  onInvite: () -> Unit,
  onCreate: (String, Image?) -> Unit,
) {
  val defaultName = tr(R.string.addNetwork_defaultName, "name" to profileName)
  var name by remember { mutableStateOf(defaultName) }
  var icon by remember { mutableStateOf<Image?>(null) }
  var submitted by remember { mutableStateOf(false) }
  val create = {
    submitted = true
    if (name.isNotBlank()) onCreate(name.trim(), icon)
  }
  Heading(
    tr(R.string.addNetwork_createTitle),
    tr(R.string.addNetwork_createDescription),
  )
  if (error != null) InputError(error)
  IconInput(icon) { icon = it }
  TextInput(
    tr(R.string.addNetwork_name),
    name,
    { name = it },
    tr(R.string.addNetwork_name),
    if (submitted && name.isBlank()) Phrase(R.string.addNetwork_nameRequired) else null,
    required = true,
    onDone = create,
  )
  FormButton(tr(R.string.common_create), Colors.buttonPrimary, !busy, create)
  Row(Modifier.fillMaxWidth().padding(top = 6.4.dp)) { LinkText(tr(R.string.addNetwork_useInvite), onClick = onInvite) }
}

@Composable
private fun CodeForm(onInvite: (Invite) -> Unit) {
  var code by remember { mutableStateOf("") }
  var error by remember { mutableStateOf<Phrase?>(null) }
  val submit = {
    val invite = Invite.parse(code)
    if (invite != null) onInvite(invite) else error = Phrase(R.string.addNetwork_inviteInvalid)
  }
  Heading(tr(R.string.addNetwork_joinTitle), tr(R.string.addNetwork_joinDescription))
  Column(Modifier.padding(top = 20.dp)) {
    TextInput(
      tr(R.string.addNetwork_invite),
      code,
      {
        code = it
        error = null
      },
      tr(R.string.addNetwork_invitePlaceholder),
      error,
      required = true,
      onDone = submit,
    )
    FormButton(tr(R.string.inviteAuth_continue), Colors.buttonPrimary, code.isNotBlank(), submit)
  }
}

@Composable
private fun AcceptForm(
  invite: Invite,
  profileName: String,
  busy: Boolean,
  error: Phrase?,
  submit: (suspend () -> Long) -> Unit,
  actions: NetworkActions,
  onReject: () -> Unit,
) {
  var alias by remember { mutableStateOf(profileName) }
  var servers by remember { mutableStateOf(invite.servers.toSet()) }
  val valid = alias.isEmpty() || validName.matches(alias)
  val join = { if (valid) submit { actions.join(invite, invite.servers.filter(servers::contains), alias) } }
  Text(
    tr(R.string.inviteAuth_header, "peer" to invite.inviter),
    size = 14.4.sp,
    color = Colors.modalDetail,
    align = TextAlign.Center,
  )
  Text(invite.networkName, Modifier.padding(top = 6.4.dp, bottom = 16.dp), 32.sp, align = TextAlign.Center)
  if (error != null) InputError(error)
  TextInput(
    tr(R.string.inviteAuth_alias),
    alias,
    { alias = it },
    tr(R.string.inviteAuth_aliasPlaceholder),
    if (valid) null else Phrase(R.string.common_nameInvalid),
    onDone = join,
  )
  Text(tr(R.string.inviteAuth_aliasDescription), Modifier.fillMaxWidth())
  if (invite.servers.isNotEmpty()) {
    Text(
      tr(R.string.inviteAuth_bootstrapServers, "count" to invite.servers.size).uppercase(),
      Modifier.fillMaxWidth().padding(top = 16.dp, bottom = 6.dp),
    )
    for (server in invite.servers) {
      Row(
        Modifier.fillMaxWidth()
          .toggleable(server in servers, null, null, role = Role.Switch) {
            servers = if (it) servers + server else servers - server
          }
          .padding(vertical = 4.dp),
        Arrangement.spacedBy(6.4.dp),
      ) {
        Switch(server in servers)
        Text(server.host().uppercase())
      }
    }
  }
  Box(Modifier.padding(top = 12.dp)) { FormButton(tr(R.string.inviteAuth_continue), Colors.input, !busy) { join() } }
  Row(Modifier.fillMaxWidth().padding(top = 6.4.dp)) { LinkText(tr(R.string.inviteAuth_reject), onClick = onReject) }
}

@Composable
private fun LinkText(label: String, size: TextUnit = 12.8.sp, onClick: () -> Unit) =
  Text(label, Modifier.clickable(role = Role.Button, onClick = onClick).padding(vertical = 6.dp), size, Colors.link)

/** A round picture, picked from the phone's. */
@Composable
private fun IconInput(icon: Image?, onPick: (Image) -> Unit) {
  val context = LocalContext.current
  val scope = rememberCoroutineScope()
  var error by remember { mutableStateOf<Phrase?>(null) }
  val picker =
    rememberLauncherForActivityResult(PickVisualMedia()) { uri ->
      if (uri != null) {
        scope.launch {
          error =
            try {
              onPick(readIcon(context, uri))
              null
            } catch (e: IOException) {
              e.phrase(R.string.common_imageUnreadable)
            }
        }
      }
    }
  Column(Modifier.padding(top = 20.dp, bottom = 30.dp), horizontalAlignment = Alignment.CenterHorizontally) {
    Column(
      Modifier.size(80.dp)
        .clip(CircleShape)
        .describedAs(R.string.addNetwork_icon)
        .clickable(role = Role.Button) { picker.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly)) }
        .drawBehind {
          if (icon == null) {
            val dash = PathEffect.dashPathEffect(floatArrayOf(6.dp.toPx(), 4.dp.toPx()))
            val width = 3.dp.toPx()
            drawCircle(Colors.iconBorder, (size.minDimension - width) / 2, Offset(size.width / 2, size.height / 2), style = Stroke(width, pathEffect = dash))
          }
        },
      Arrangement.Center,
      Alignment.CenterHorizontally,
    ) {
      if (icon == null) {
        Icon(Icons.addPhoto, Modifier.size(30.dp))
        Text(tr(R.string.common_upload).uppercase(), size = 12.8.sp)
      } else {
        val data = remember(icon) { icon.data_.toByteArray() }
        AsyncImage(data, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
      }
    }
    error?.let { Box(Modifier.padding(top = 8.dp)) { InputError(it) } }
  }
}
