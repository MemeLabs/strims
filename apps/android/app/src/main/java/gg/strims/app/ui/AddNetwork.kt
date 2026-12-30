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
import androidx.compose.foundation.layout.ColumnScope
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.onFocusChanged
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
import gg.strims.app.session.Link
import gg.strims.app.session.MAX_SHOWN_NAME
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworksState
import gg.strims.app.session.host
import gg.strims.app.session.lookUp
import gg.strims.type.Image
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.HttpUrl

sealed interface AddNetworkPage {
  data object Create : AddNetworkPage

  data object Code : AddNetworkPage

  data class Accept(val invite: Invite) : AddNetworkPage
}

private val validName = Regex("[A-Za-z0-9_]{3,20}")

/** Adds a network in [scope], so it's added even if the dialog closes first; then only a failure is told of. */
private class Adding(
  private val scope: CoroutineScope,
  private val dialog: CoroutineScope,
  private val toasts: Toasts,
  private val onAdded: (Long) -> Unit,
) {
  var busy by mutableStateOf(false)
    private set

  var error by mutableStateOf<Phrase?>(null)

  fun submit(f: suspend () -> Long) {
    if (busy) return
    busy = true
    error = null
    scope.launch {
      try {
        val id = f()
        if (dialog.isActive) onAdded(id)
      } catch (e: IOException) {
        onFailure(e)
      } catch (e: TimeoutCancellationException) {
        onFailure(e)
      } finally {
        busy = false
      }
    }
  }

  private fun onFailure(e: Exception) {
    if (dialog.isActive) error = e.phrase(R.string.addNetwork_failed)
    else toasts.error(Phrase(R.string.addNetwork_failed), e)
  }
}

@Composable
private fun rememberAdding(scope: CoroutineScope?, onAdded: (Long) -> Unit): Adding {
  val dialog = rememberCoroutineScope()
  val toasts = LocalToasts.current
  val added by rememberUpdatedState(onAdded)
  return remember(scope, toasts) { Adding(scope ?: dialog, dialog, toasts) { added(it) } }
}

/** Creates a network, or joins one by an invite string, then selects it. Calls are made in [scope], which outlives it. */
@Composable
fun AddNetworkDialog(
  profileName: String,
  networks: NetworksState,
  actions: NetworkActions,
  onClose: () -> Unit,
  initialPage: AddNetworkPage = AddNetworkPage.Create,
  scope: CoroutineScope? = null,
) {
  var page by remember { mutableStateOf(initialPage) }
  val adding =
    rememberAdding(scope) {
      actions.select(it)
      onClose()
    }
  val open = { next: AddNetworkPage ->
    adding.error = null
    page = next
  }
  Dialog(
    onDismissRequest = { if (page == initialPage) onClose() else open(AddNetworkPage.Create) },
    DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
  ) {
    (page as? AddNetworkPage.Accept)?.let { accept ->
      InvitePage { AcceptForm(accept.invite, profileName, adding, actions, onClose) }
      return@Dialog
    }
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
          when (page) {
            AddNetworkPage.Create ->
              CreateForm(profileName, adding.busy, adding.error, onInvite = { open(AddNetworkPage.Code) }) { name, icon ->
                adding.submit { actions.create(name, icon) }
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
            is AddNetworkPage.Accept -> {}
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

/** An invitation, over everything: only what is in the form leaves it, or Back. */
@Composable
private fun InvitePage(content: @Composable ColumnScope.() -> Unit) =
  Box(
    Modifier.fillMaxSize()
      .background(Colors.layoutBody)
      .safeDrawingPadding()
      .verticalScroll(rememberScrollState())
      .padding(start = 10.dp, top = 100.dp, end = 10.dp, bottom = 10.dp),
    Alignment.TopCenter,
  ) {
    val shape = RoundedCornerShape(6.4.dp)
    Column(
      Modifier.widthIn(max = 480.dp)
        .fillMaxWidth()
        .shadow(8.dp, shape)
        .background(Colors.modal, shape)
        .padding(20.dp),
      horizontalAlignment = Alignment.CenterHorizontally,
      content = content,
    )
  }

private sealed interface Lookup {
  /** The user has yet to agree to the server being asked. */
  data object Ask : Lookup

  data object Loading : Lookup

  data object Failed : Lookup

  data class Found(val invite: Invite) : Lookup
}

/** Joins a network by a link to an invitation, then selects it. */
@Composable
fun InviteLinkDialog(
  link: Link.Invite,
  profileName: String,
  networks: NetworksState,
  actions: NetworkActions,
  scope: CoroutineScope?,
  onClose: () -> Unit,
  lookUp: suspend (Link.Invite) -> Invite = Link.Invite::lookUp,
) {
  var state by remember(link) { mutableStateOf<Lookup>(Lookup.Ask) }
  val select = { id: Long ->
    actions.select(id)
    onClose()
  }
  // One link's joining isn't the next's.
  val adding = key(link) { rememberAdding(scope, select) }
  LaunchedEffect(link, state == Lookup.Loading) {
    if (state != Lookup.Loading) return@LaunchedEffect
    state =
      try {
        Lookup.Found(lookUp(link))
      } catch (_: IOException) {
        Lookup.Failed
      } catch (_: TimeoutCancellationException) {
        Lookup.Failed
      }
  }
  val joined = (state as? Lookup.Found)?.let { found -> networks.networks.values.find { it.key == found.invite.networkKey } }
  // Joining one adds it before the call returns.
  if (joined != null && !adding.busy) LaunchedEffect(joined.id) { select(joined.id) }
  Dialog(onClose, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
    InvitePage {
      when (val s = state) {
        Lookup.Ask -> {
          val address = link.server.run { if (port == HttpUrl.defaultPort(scheme)) host else "$host:$port" }
          Text(tr(R.string.inviteAuth_lookUp, "host" to address), align = TextAlign.Center)
          Box(Modifier.padding(top = 12.dp)) {
            FormButton(tr(R.string.inviteAuth_continue), Colors.input, true) { state = Lookup.Loading }
          }
          Row(Modifier.fillMaxWidth().padding(top = 6.4.dp)) {
            LinkText(tr(R.string.inviteAuth_reject), onClick = onClose)
          }
        }
        Lookup.Loading -> Text(tr(R.string.inviteAuth_loading), Modifier.fillMaxWidth())
        Lookup.Failed -> {
          Text(tr(R.string.inviteAuth_error), Modifier.fillMaxWidth().padding(bottom = 8.dp))
          Row(Modifier.fillMaxWidth()) { Link(tr(R.string.inviteAuth_continue), onClose) }
        }
        is Lookup.Found -> AcceptForm(s.invite, profileName, adding, actions, onClose)
      }
    }
  }
}

/** Asks before a link opens a stream that [network]'s directory doesn't list. */
@Composable
fun UnlistedStreamDialog(network: String, onOpen: () -> Unit, onClose: () -> Unit) =
  Dialog(onClose) {
    val shape = RoundedCornerShape(10.dp)
    Column(
      Modifier.widthIn(max = 400.dp).background(Colors.modal, shape).padding(20.dp),
      Arrangement.spacedBy(16.dp),
    ) {
      Text(tr(R.string.directory_linkUnlisted, "network" to network))
      ButtonSet {
        Link(tr(R.string.cancel), onClose)
        PrimaryButton(tr(R.string.directory_linkOpen), onOpen)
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
  adding: Adding,
  actions: NetworkActions,
  onReject: () -> Unit,
) {
  var alias by remember { mutableStateOf(profileName) }
  var servers by remember { mutableStateOf(invite.servers.toSet()) }
  // The alias when it was last left. Once submitted, it's checked as it's typed.
  var checked by remember { mutableStateOf(profileName) }
  var focused by remember { mutableStateOf(false) }
  var submitted by remember { mutableStateOf(false) }
  val valid = { name: String -> name.isEmpty() || validName.matches(name) }
  val join = {
    submitted = true
    if (valid(alias)) adding.submit { actions.join(invite, invite.servers.filter(servers::contains), alias) }
  }
  Text(
    tr(R.string.inviteAuth_header, "peer" to invite.inviter),
    size = 14.4.sp,
    color = Colors.modalDetail,
    align = TextAlign.Center,
  )
  Text(invite.networkName, Modifier.padding(top = 6.4.dp, bottom = 16.dp), 32.sp, align = TextAlign.Center)
  adding.error?.let { InputError(it) }
  TextInput(
    tr(R.string.inviteAuth_alias),
    alias,
    { alias = it },
    tr(R.string.inviteAuth_aliasPlaceholder),
    if (valid(if (submitted) alias else checked)) null else Phrase(R.string.common_nameInvalid),
    modifier =
      Modifier.onFocusChanged {
        if (focused && !it.isFocused) checked = alias
        focused = it.isFocused
      },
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
        Text(server.host().take(MAX_SHOWN_NAME).uppercase())
      }
    }
  }
  Box(Modifier.padding(top = 12.dp)) { FormButton(tr(R.string.inviteAuth_continue), Colors.input, !adding.busy) { join() } }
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
