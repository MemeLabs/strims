// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.Context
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import gg.strims.app.chat.ChatController
import gg.strims.app.node.LocalNode
import gg.strims.app.node.deviceNetworks
import gg.strims.app.node.followNetworks
import gg.strims.app.player.GoogleCaster
import gg.strims.app.player.StreamPlayer
import gg.strims.app.session.ListingsMap
import gg.strims.app.session.NetworkController
import gg.strims.app.session.Session
import gg.strims.app.session.fold
import gg.strims.app.session.rooms
import gg.strims.app.session.shown
import gg.strims.app.ui.AddNetworkDialog
import gg.strims.app.ui.LandingPage
import gg.strims.app.ui.LinkedProfileList
import gg.strims.app.ui.Loading
import gg.strims.app.ui.LocalChatOnLeft
import gg.strims.app.ui.MainLayout
import gg.strims.app.ui.NetworkNav
import gg.strims.app.ui.ProfileForm
import gg.strims.app.ui.chat.ChatPane
import gg.strims.app.ui.rememberDrawerState
import gg.strims.app.ui.settings.ChatOnLeft
import gg.strims.app.ui.settings.SettingsOverlay
import gg.strims.app.ui.tr
import gg.strims.auth.v1.LinkedProfile
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import gg.strims.network.v1.directory.ListingContentType
import gg.strims.network.v1.directory.Network
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

class AppModel(app: android.app.Application) : AndroidViewModel(app) {
  private val node = LocalNode.get(app)
  val session = Session(File(app.filesDir, "profiles"), node)
  val listings = MutableStateFlow<ListingsMap>(emptyMap())
  val player = StreamPlayer(app, viewModelScope, GoogleCaster(app))
  val chat = ChatController(viewModelScope)
  val networks = NetworkController(viewModelScope)

  private val prefs = app.getSharedPreferences("appearance", Context.MODE_PRIVATE)
  val chatOnLeft = MutableStateFlow(prefs.getBoolean("chat_on_left", false))

  fun setChatOnLeft(value: Boolean) {
    prefs.edit { putBoolean("chat_on_left", value) }
    chatOnLeft.value = value
  }

  private val device = deviceNetworks(app).stateIn(viewModelScope, SharingStarted.Eagerly, null)

  init {
    viewModelScope.launch { device.filterNotNull().collect(node::setNetwork) }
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
}

class MainActivity : ComponentActivity() {
  private val model: AppModel by viewModels()

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    setContent { App(model) }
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
  if (session.loading) return Loading()
  if (session.profile != null) {
    LaunchedEffect(Unit) {
      page = null
      filled = null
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
        chat = { d, modifier -> ChatPane(chat, listings.rooms(), model.chat, d, modifier) },
        drawer = drawer,
        // As the web's, a stream opened by a link goes in the first network, or the one showing.
        embedNetwork =
          (networks.networks[networks.selected] ?: networks.ordered.firstOrNull())
            ?.let { Network(it.id, it.name, it.key) } ?: Network(),
        settings = { open, onClose ->
          val left = ChatOnLeft(chatOnLeft, model::setChatOnLeft)
          SettingsOverlay(open, session.frontend, model.viewModelScope, left, onClose)
        },
      )
    }
    if (adding) {
      AddNetworkDialog(session.profile?.name.orEmpty(), networks, model.networks, onClose = { adding = false })
    }
    return
  }

  val start = if (session.linkedProfiles.isEmpty()) Landing.Login else Landing.Profiles
  val shown = page ?: start
  val profile = filled?.let(LinkedProfile.ADAPTER::decode)
  val fill = { name: String, address: String ->
    filled = LinkedProfile(name = name, server_address = address).encode()
  }
  BackHandler(shown != start) { page = null }
  LandingPage {
    when (shown) {
      Landing.Profiles ->
        LinkedProfileList(
          session.linkedProfiles,
          onSelect = {
            model.launch {
              if (!signIn(it)) {
                fill(it.name, it.server_address)
                page = Landing.Login
              }
            }
          },
          onCreate = { page = Landing.SignUp },
          onNewLogin = {
            filled = null
            page = Landing.Login
          },
        )
      Landing.Login ->
        ProfileForm(
          tr(R.string.landing_logIn),
          tr(R.string.landing_createProfile),
          onSecondary = { page = Landing.SignUp },
          onSubmit = {
            page = shown
            fill(it.name, it.serverAddress)
            model.launch { signIn(it) }
          },
          error = session.error,
          initialName = profile?.name.orEmpty(),
          initialServerAddress = profile?.server_address.orEmpty(),
        )
      Landing.SignUp ->
        ProfileForm(
          tr(R.string.landing_createProfile),
          tr(R.string.landing_logIn),
          onSecondary = { page = Landing.Login },
          onSubmit = {
            page = shown
            fill(it.name, it.serverAddress)
            model.launch { signUp(it) }
          },
          error = session.error,
          initialName = profile?.name.orEmpty(),
          initialServerAddress = profile?.server_address.orEmpty(),
          initialPersist = true,
        )
    }
  }
}
