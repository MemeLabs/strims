// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.withStarted
import gg.strims.app.chat.ChatController
import gg.strims.app.node.LocalNode
import gg.strims.app.node.deviceNetworks
import gg.strims.app.node.followNetworks
import gg.strims.app.player.GoogleCaster
import gg.strims.app.player.StreamPlayer
import gg.strims.app.session.DirectoryItem
import gg.strims.app.session.Link
import gg.strims.app.session.LinkTarget
import gg.strims.app.session.ListingsMap
import gg.strims.app.session.MAX_LINK_LENGTH
import gg.strims.app.session.NetworkActions
import gg.strims.app.session.NetworkController
import gg.strims.app.session.NetworksState
import gg.strims.app.session.Session
import gg.strims.app.session.findLink
import gg.strims.app.session.fold
import gg.strims.app.session.parseLink
import gg.strims.app.session.rooms
import gg.strims.app.session.shown
import gg.strims.app.ui.AddNetworkDialog
import gg.strims.app.ui.InviteLinkDialog
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.LinkedProfileList
import gg.strims.app.ui.Loading
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.MainLayout
import gg.strims.app.ui.NetworkNav
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.ToastHost
import gg.strims.app.ui.Toasts
import gg.strims.app.ui.UnlistedStreamDialog
import gg.strims.app.ui.chat.ChatPane
import gg.strims.app.ui.rememberDrawerState
import gg.strims.app.ui.settings.ChatOnLeft
import gg.strims.app.ui.settings.SettingsOverlay
import gg.strims.app.ui.tr
import gg.strims.auth.v1.LinkedProfile
import gg.strims.auth.v1.PairingToken
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import gg.strims.network.v1.directory.ListingContentType
import gg.strims.network.v1.directory.Network
import gg.strims.notification.v1.Notification
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import okio.ByteString.Companion.toByteString

class AppModel(app: android.app.Application, private val saved: SavedStateHandle) : AndroidViewModel(app) {
  private val node = LocalNode.get(app)
  val session = Session(File(app.filesDir, "profiles"), node)
  val listings = MutableStateFlow<ListingsMap>(emptyMap())
  val player = StreamPlayer(app, viewModelScope, GoogleCaster(app))
  val chat = ChatController(viewModelScope)
  val toasts = Toasts(viewModelScope)
  val networks = NetworkController(viewModelScope, saved.get<ByteArray>(NETWORK)?.toByteString())

  private val prefs = app.getSharedPreferences("appearance", Context.MODE_PRIVATE)
  val chatOnLeft = MutableStateFlow(prefs.getBoolean("chat_on_left", false))

  fun setChatOnLeft(value: Boolean) {
    prefs.edit { putBoolean("chat_on_left", value) }
    chatOnLeft.value = value
  }

  /** The link the app was asked to open, until it has; kept while the user signs in. */
  val link: StateFlow<String?> = saved.getStateFlow(LINK, null)

  fun openLink(url: String?) {
    // Android ends an app that saves too much. One cut short is still too long to open.
    saved[LINK] = url?.take(MAX_LINK_LENGTH + 1)
  }

  private val device = deviceNetworks(app).stateIn(viewModelScope, SharingStarted.Eagerly, null)

  init {
    chat.onFailure = {
      // Closing the connection fails the calls still under way.
      if (session.state.value.profile != null) toasts.show(it, status = Notification.Status.STATUS_ERROR)
    }
    viewModelScope.launch { device.filterNotNull().collect(node::setNetwork) }
    viewModelScope.launch {
      networks.state.map { it.wanted }.distinctUntilChanged().collect { saved[NETWORK] = it?.toByteArray() }
    }
    viewModelScope.launch { listings.collect { player.update(it.shown()) } }
    viewModelScope.launch {
      session.state.map { it.frontend }.distinctUntilChanged().collectLatest { frontend ->
        listings.value = emptyMap()
        player.close()
        val req =
          FrontendWatchListingsRequest(
            content_types =
              listOf(
                ListingContentType.LISTING_CONTENT_TYPE_MEDIA,
                ListingContentType.LISTING_CONTENT_TYPE_EMBED,
                ListingContentType.LISTING_CONTENT_TYPE_CHAT,
              )
          )
        try {
          if (frontend == null) return@collectLatest
          coroutineScope {
            launch { chat.run(frontend, session.state.value.profile?.key?.public_) }
            launch { networks.run(frontend) }
            session.state.value.notifications?.let { launch { toasts.follow(it) } }
            if (session.state.value.local) launch { followNetworks(device, frontend.webRtc) }
            frontend.directory.watchListings(req).collect { res -> listings.update { it.fold(res.events) } }
          }
        } catch (_: IOException) {
          session.signOut()
        }
      }
    }
  }

  fun launch(f: suspend Session.() -> Unit) = viewModelScope.launch { session.f() }

  override fun onCleared() {
    player.release()
    session.signOut()
    CoroutineScope(Dispatchers.IO).launch { node.stop() }
  }

  private companion object {
    const val LINK = "link"
    const val NETWORK = "network"
  }
}

class MainActivity : ComponentActivity() {
  private val model: AppModel by viewModels()

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    if (savedInstanceState == null) open(intent)
    setContent { ToastHost(model.toasts) { App(model) } }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    open(intent)
  }

  private fun open(intent: Intent) {
    // The recent apps' list starts the app with the intent it last had.
    if (intent.action != Intent.ACTION_VIEW || intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
    model.openLink(intent.dataString)
  }

  override fun onStart() {
    super.onStart()
    model.player.setForeground(true)
    model.chat.setForeground(true)
  }

  override fun onStop() {
    super.onStop()
    model.player.setForeground(false)
    model.chat.setForeground(false)
  }
}

private enum class Landing { Profiles, Login, SignUp }

@Composable
private fun App(model: AppModel) {
  val session by model.session.state.collectAsState()
  // Kept through a sign-in that fails.
  var page by rememberSaveable { mutableStateOf<Landing?>(null) }
  var filled by rememberSaveable { mutableStateOf<ByteArray?>(null) }
  // It holds a profile's keys, so it isn't saved.
  var pairingToken by remember { mutableStateOf<PairingToken?>(null) }
  if (session.loading) return Loading()
  if (session.profile != null) {
    LaunchedEffect(Unit) {
      page = null
      filled = null
      pairingToken = null
    }
    val listings by model.listings.collectAsState()
    val player by model.player.state.collectAsState()
    val chat by model.chat.state.collectAsState()
    val networks by model.networks.state.collectAsState()
    var adding by rememberSaveable { mutableStateOf(false) }
    val drawer = rememberDrawerState()
    val chatShown = drawer.open && !drawer.covered
    LaunchedEffect(chatShown) { model.chat.setShown(chatShown) }
    val chatOnLeft by model.chatOnLeft.collectAsState()
    CompositionLocalProvider(LocalChatOnLeft provides chatOnLeft) {
      MainLayout(
        listings.shown(),
        model.player.player,
        player,
        onOpen = { item -> session.frontend?.let { model.player.open(it, item) } },
        onTogglePlaying = model.player::togglePlaying,
        onToggleMuted = model.player::toggleMuted,
        stream = model.player,
        onClose = model.player::close,
        nav = { NetworkNav(networks, model.networks::select, model.networks::move, { adding = true }, it) },
        network = networks.selected,
        onHome = { model.networks.select(null) },
        chat = { d, modifier ->
          ChatPane(
            chat,
            listings.rooms(),
            model.chat,
            d,
            modifier,
            onOpen = { item ->
              // A network without a room is known by its key alone.
              val network = networks.ordered.find { it.key == item.network.key }
              val known = if (network == null) item else item.copy(network = Network(network.id, network.name, network.key))
              session.frontend?.let { model.player.open(it, known) }
              d.reveal()
            },
          )
        },
        drawer = drawer,
        // As the web's, a stream opened by a link goes in the first network, or the one showing.
        embedNetwork =
          (networks.networks[networks.selected] ?: networks.ordered.firstOrNull())
            ?.let { Network(it.id, it.name, it.key) } ?: Network(),
        settings = { open, onClose ->
          val left = ChatOnLeft(chatOnLeft, model::setChatOnLeft)
          SettingsOverlay(open, session.frontend, model.viewModelScope, left, onClose)
        },
        onSwapSides = { model.setChatOnLeft(!chatOnLeft) },
      )
    }
    if (adding) {
      AddNetworkDialog(
        session.profile?.name.orEmpty(),
        networks,
        model.networks,
        onClose = { adding = false },
        scope = model.viewModelScope,
      )
    }
    session.frontend?.let { frontend ->
      OpenLink(model, session.profile?.name.orEmpty(), networks) { stream ->
        // Nothing is to cover what the link opened.
        adding = false
        if (stream != null) model.player.open(frontend, stream)
        drawer.reveal()
        drawer.open = stream != null
      }
    }
    return
  }

  val start = if (session.linkedProfiles.isEmpty()) Landing.SignUp else Landing.Profiles
  // Each form opens blank.
  val open = { next: Landing? ->
    filled = null
    pairingToken = null
    page = next
  }
  val shown = page ?: start
  val profile = filled?.let(LinkedProfile.ADAPTER::decode)
  val fill = { name: String, address: String ->
    filled = LinkedProfile(name = name, server_address = address).encode()
  }
  BackHandler(shown != start) { open(null) }
  LandingPage {
    when (shown) {
      Landing.Profiles ->
        LinkedProfileList(
          session.linkedProfiles,
          onSelect = {
            model.launch {
              if (!signIn(it)) {
                fill(it.name, it.server_address)
                pairingToken = null
                page = Landing.Login
              }
            }
          },
          onCreate = { open(Landing.SignUp) },
          onNewLogin = { open(Landing.Login) },
        )
      Landing.Login ->
        ProfileForm(
          tr(R.string.landing_logIn),
          tr(R.string.landing_createProfile),
          onSecondary = { open(Landing.SignUp) },
          onSubmit = {
            page = shown
            fill(it.name, it.serverAddress)
            model.launch { signIn(it) }
          },
          error = session.error,
          initialName = profile?.name.orEmpty(),
          initialServerAddress = profile?.server_address.orEmpty(),
          pairingToken = pairingToken,
          onPairingToken = { pairingToken = it },
        )
      Landing.SignUp ->
        ProfileForm(
          tr(R.string.landing_createProfile),
          tr(R.string.landing_logIn),
          onSecondary = { open(if (session.linkedProfiles.isEmpty()) Landing.Login else Landing.Profiles) },
          onSubmit = {
            page = shown
            fill(it.name, it.serverAddress)
            model.launch { signUp(it) }
          },
          error = session.error,
          initialName = profile?.name.orEmpty(),
          initialServerAddress = profile?.server_address.orEmpty(),
          initialPersist = true,
          newProfile = true,
        )
    }
  }
}

/**
 * Opens the link the app was asked to, if any. Only a stream its network lists opens unasked. [onOpen] is given the
 * stream to open, or null once a network is selected.
 */
@Composable
private fun OpenLink(model: AppModel, profileName: String, networks: NetworksState, onOpen: (DirectoryItem?) -> Unit) {
  val url by model.link.collectAsState()
  val link = remember(url) { url?.let(::parseLink) }
  var unlisted by remember(url) { mutableStateOf<DirectoryItem?>(null) }
  val lifecycle = LocalLifecycleOwner.current.lifecycle
  // Another link may have come since.
  val done = { if (model.link.value == url) model.openLink(null) }
  LaunchedEffect(url) {
    if (url == null) return@LaunchedEffect
    val target =
      when (link) {
        null -> {
          model.toasts.show(Phrase(R.string.directory_linkInvalid), status = Notification.Status.STATUS_ERROR)
          return@LaunchedEffect done()
        }
        is Link.Invite -> return@LaunchedEffect
        is Link.Directory -> findLink(link, model.networks.state)
        is Link.Stream -> findLink(link, model.networks.state, model.listings)
      }
    // In the background, what is shown is missed, and the same link opened again isn't seen to have changed.
    lifecycle.withStarted {}
    if (model.link.value != url) return@LaunchedEffect
    when (target) {
      LinkTarget.NotMember ->
        model.toasts.show(Phrase(R.string.directory_linkNotMember), status = Notification.Status.STATUS_ERROR)
      is LinkTarget.Directory -> {
        model.networks.select(target.networkId)
        onOpen(null)
      }
      is LinkTarget.Stream ->
        if (target.listed) {
          onOpen(target.item)
        } else {
          unlisted = target.item
          return@LaunchedEffect
        }
    }
    done()
  }
  if (link is Link.Invite) {
    val actions =
      object : NetworkActions by model.networks {
        override fun select(id: Long?) {
          model.networks.select(id)
          onOpen(null)
        }
      }
    InviteLinkDialog(link, profileName, networks, actions, model.viewModelScope, onClose = done)
  }
  unlisted?.let { item ->
    UnlistedStreamDialog(
      item.network.name,
      onOpen = {
        done()
        onOpen(item)
      },
      onClose = done,
    )
  }
}
