// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import android.content.Context
import androidx.annotation.StringRes
import androidx.mediarouter.media.MediaRouter
import com.google.android.gms.cast.CastMediaControlIntent
import com.google.android.gms.cast.CastStatusCodes
import com.google.android.gms.cast.HlsSegmentFormat
import com.google.android.gms.cast.HlsVideoSegmentFormat
import com.google.android.gms.cast.MediaInfo
import com.google.android.gms.cast.MediaLoadRequestData
import com.google.android.gms.cast.MediaMetadata
import com.google.android.gms.cast.MediaStatus
import com.google.android.gms.cast.framework.CastContext
import com.google.android.gms.cast.framework.CastOptions
import com.google.android.gms.cast.framework.CastSession
import com.google.android.gms.cast.framework.OptionsProvider
import com.google.android.gms.cast.framework.SessionManagerListener
import com.google.android.gms.cast.framework.SessionProvider
import com.google.android.gms.cast.framework.media.CastMediaOptions
import com.google.android.gms.cast.framework.media.RemoteMediaClient
import gg.strims.app.Phrase
import gg.strims.app.R
import java.net.URI
import java.util.concurrent.Executors
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

data class CastDevice(val id: String, val name: String)

data class CastState(
  /** The receivers on the network. */
  val devices: List<CastDevice> = emptyList(),
  /** The receiver of the session there is. */
  val device: String? = null,
  /** The swarm URI of the stream it plays. */
  val casting: String? = null,
)

/** Plays streams on other devices. Its functions are called on the main thread. */
interface Caster {
  val state: StateFlow<CastState>

  /** Looks for receivers harder, at a cost in battery, while [active]. */
  fun search(active: Boolean)

  /** Plays the HLS at [url] on [device], or where the session there is plays. Gives why it couldn't. */
  suspend fun cast(device: CastDevice?, swarmUri: String, url: String, title: String): Phrase?

  /** Ends the session, and what the receiver plays. */
  fun stop()

  /** Lets go of the device, for good; a session goes on. */
  fun release() {}
}

/** Whether another device could fetch [url]: http or https, and not from a loopback address. */
fun reachable(url: String): Boolean {
  val uri = runCatching { URI(url) }.getOrNull() ?: return false
  if (uri.scheme?.lowercase() !in setOf("http", "https")) return false
  val host = uri.host?.lowercase()?.removeSurrounding("[", "]") ?: return false
  return host != "localhost" &&
    !host.endsWith(".localhost") &&
    host != "::1" &&
    !Regex("127\\.\\d+\\.\\d+\\.\\d+").matches(host)
}

/** The manifest names this class to the Cast SDK, which makes it. */
class CastOptionsProvider : OptionsProvider {
  override fun getCastOptions(context: Context): CastOptions =
    CastOptions.Builder()
      .setReceiverApplicationId(CastMediaControlIntent.DEFAULT_MEDIA_RECEIVER_APPLICATION_ID)
      .setCastMediaOptions(CastMediaOptions.Builder().setNotificationOptions(null).build())
      .build()

  override fun getAdditionalSessionProviders(context: Context): List<SessionProvider>? = null
}

/** Casts to Google Cast's default receiver. A device without Google Play services finds no receivers. */
class GoogleCaster(context: Context) : Caster {
  private val mutableState = MutableStateFlow(CastState())
  override val state: StateFlow<CastState> = mutableState

  private val router = MediaRouter.getInstance(context)
  private var cast: CastContext? = null
  private val executor = Executors.newSingleThreadExecutor()
  private var released = false
  private var starting: CompletableDeferred<CastSession>? = null

  init {
    try {
      CastContext.getSharedInstance(context, executor).addOnSuccessListener(::attach)
    } catch (_: RuntimeException) {
      // The SDK throws where its Play services module can't load.
    }
  }

  private val routes =
    object : MediaRouter.Callback() {
      override fun onRouteAdded(router: MediaRouter, route: MediaRouter.RouteInfo) = findDevices()

      override fun onRouteRemoved(router: MediaRouter, route: MediaRouter.RouteInfo) = findDevices()

      override fun onRouteChanged(router: MediaRouter, route: MediaRouter.RouteInfo) = findDevices()
    }

  private val media =
    object : RemoteMediaClient.Callback() {
      override fun onStatusUpdated() = readMedia()
    }

  private val sessions =
    object : SessionManagerListener<CastSession> {
      override fun onSessionStarting(session: CastSession) {}

      override fun onSessionStarted(session: CastSession, id: String) = started(session)

      override fun onSessionStartFailed(session: CastSession, error: Int) = ended(error)

      override fun onSessionEnding(session: CastSession) {}

      override fun onSessionEnded(session: CastSession, error: Int) = ended(error)

      override fun onSessionResuming(session: CastSession, id: String) {}

      override fun onSessionResumed(session: CastSession, wasSuspended: Boolean) = started(session)

      override fun onSessionResumeFailed(session: CastSession, error: Int) = ended(error)

      override fun onSessionSuspended(session: CastSession, reason: Int) {}
    }

  private fun attach(context: CastContext) {
    if (released) return
    cast = context
    context.sessionManager.addSessionManagerListener(sessions, CastSession::class.java)
    context.sessionManager.currentCastSession?.let(::started)
    search(false)
  }

  override fun search(active: Boolean) {
    val selector = cast?.mergedSelector ?: return
    // Adding a callback again only adds to its flags.
    router.removeCallback(routes)
    router.addCallback(selector, routes, if (active) MediaRouter.CALLBACK_FLAG_REQUEST_DISCOVERY else 0)
    findDevices()
  }

  private fun castRoutes(): List<MediaRouter.RouteInfo> {
    val selector = cast?.mergedSelector ?: return emptyList()
    return router.routes.filter { !it.isDefault && it.isEnabled && it.matchesSelector(selector) }
  }

  private fun findDevices() = mutableState.update { s ->
    s.copy(devices = castRoutes().map { CastDevice(it.id, it.name) }.sortedBy { it.name.lowercase() })
  }

  private fun started(session: CastSession) {
    session.remoteMediaClient?.registerCallback(media)
    mutableState.update { it.copy(device = session.castDevice?.friendlyName.orEmpty()) }
    readMedia()
    starting?.complete(session)
  }

  private fun ended(error: Int) {
    mutableState.update { it.copy(device = null, casting = null) }
    starting?.completeExceptionally(CastException(error))
  }

  /** A session resumed, or shared with another of the user's apps, comes with what it plays. */
  private fun readMedia() {
    val status = cast?.sessionManager?.currentCastSession?.remoteMediaClient?.mediaStatus ?: return
    val over = status.playerState == MediaStatus.PLAYER_STATE_IDLE && status.idleReason != MediaStatus.IDLE_REASON_NONE
    val swarm = status.mediaInfo?.customData?.optString(SWARM_URI)?.takeIf { it.isNotEmpty() && !over }
    mutableState.update { it.copy(casting = swarm) }
  }

  override suspend fun cast(device: CastDevice?, swarmUri: String, url: String, title: String): Phrase? {
    val session =
      try {
        cast?.sessionManager?.currentCastSession ?: start(device)
      } catch (e: CastException) {
        return failure(R.string.player_castFailed, e.code)
      }
    val info =
      MediaInfo.Builder(url)
        .setContentType("application/x-mpegurl")
        .setStreamType(MediaInfo.STREAM_TYPE_LIVE)
        .setHlsSegmentFormat(HlsSegmentFormat.FMP4)
        .setHlsVideoSegmentFormat(HlsVideoSegmentFormat.FMP4)
        .setMetadata(
          MediaMetadata(MediaMetadata.MEDIA_TYPE_GENERIC).apply { putString(MediaMetadata.KEY_TITLE, title) }
        )
        .setCustomData(JSONObject().put(SWARM_URI, swarmUri))
        .build()
    val request = MediaLoadRequestData.Builder().setMediaInfo(info).setAutoplay(true).build()
    val loaded = CompletableDeferred<Int>()
    val client = session.remoteMediaClient ?: return failure(R.string.player_castFailed, CastStatusCodes.NETWORK_ERROR)
    client.load(request).setResultCallback { loaded.complete(it.status.statusCode) }
    val code = withTimeoutOrNull(TIMEOUT) { loaded.await() } ?: CastStatusCodes.TIMEOUT
    if (code != CastStatusCodes.SUCCESS) return failure(R.string.player_castRefused, code)
    mutableState.update { it.copy(casting = swarmUri) }
    return null
  }

  /** The SDK starts a session with the route selected. */
  private suspend fun start(device: CastDevice?): CastSession {
    val route = castRoutes().find { it.id == device?.id } ?: throw CastException(CastStatusCodes.NETWORK_ERROR)
    val session = CompletableDeferred<CastSession>()
    starting = session
    router.selectRoute(route)
    var started: CastSession? = null
    try {
      started = withTimeoutOrNull(TIMEOUT) { session.await() }
      return started ?: throw CastException(CastStatusCodes.TIMEOUT)
    } finally {
      // It could still start, with nothing to play.
      if (started == null) stop()
    }
  }

  private class CastException(val code: Int) : Exception()

  private fun failure(@StringRes what: Int, code: Int): Phrase {
    val why = Phrase.Quote(CastStatusCodes.getStatusCodeString(code))
    return Phrase(R.string.common_errorDetail, "what" to Phrase(what), "why" to why)
  }

  override fun release() {
    released = true
    router.removeCallback(routes)
    val sessionManager = cast?.sessionManager
    sessionManager?.removeSessionManagerListener(sessions, CastSession::class.java)
    sessionManager?.currentCastSession?.remoteMediaClient?.unregisterCallback(media)
    executor.shutdown()
  }

  override fun stop() {
    cast?.sessionManager?.endCurrentSession(true)
  }

  private companion object {
    const val SWARM_URI = "swarmUri"
    val TIMEOUT = 30.seconds
  }
}
