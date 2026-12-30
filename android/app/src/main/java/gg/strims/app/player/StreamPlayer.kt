// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import android.net.Uri
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.text.Cue
import androidx.media3.common.text.CueGroup
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.hls.HlsManifest
import androidx.media3.exoplayer.hls.HlsMediaSource
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.StreamActions
import gg.strims.network.v1.directory.FrontendJoinRequest
import gg.strims.network.v1.directory.FrontendPartRequest
import gg.strims.network.v1.directory.FrontendPublishRequest
import gg.strims.network.v1.directory.FrontendUnpublishRequest
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingQuery
import gg.strims.video.v1.HLSEgressOpenStreamRequest
import java.io.IOException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.Request
import okio.ByteString

data class PlayerState(
  /** The listing playing, as it was when opened. */
  val source: DirectoryItem? = null,
  val playing: Boolean = false,
  /** Paused by the viewer, or by the system for another app's audio. */
  val paused: Boolean = false,
  val muted: Boolean = false,
  val aspectRatio: Float = 16f / 9,
  /** Why the stream can't play; null while it can. */
  val failure: Phrase? = null,
  /** The renditions the viewer can pick, largest first; none for a stream of one. */
  val qualities: List<Rendition> = emptyList(),
  /** The ids of the rendition playing and the one picked; null leaves the choice to the player. */
  val quality: String? = null,
  val pickedQuality: String? = null,
  val captionKinds: List<CaptionKind> = emptyList(),
  val captions: CaptionKind? = null,
  val cues: List<Cue> = emptyList(),
  val cast: CastState = CastState(),
  val castConnecting: Boolean = false,
  /** Why the last cast failed, for a few seconds. */
  val castError: Phrase? = null,
) {
  /** Another device plays the stream, so this one plays nothing. */
  val casting: Boolean
    get() = cast.casting != null && cast.casting == source?.item?.listing?.media?.swarm_uri
}

/** Plays a listing's stream from the node's HLS egress. An embed's plays in its service's player instead. */
class StreamPlayer(
  private val context: Context,
  private val scope: CoroutineScope,
  private val caster: Caster,
) : StreamActions {
  private val prefs = context.getSharedPreferences("player", Context.MODE_PRIVATE)
  private val http = RpcClient.defaultHttp

  private val mutableState = MutableStateFlow(PlayerState(muted = prefs.getBoolean(MUTED, false)))
  val state: StateFlow<PlayerState> = mutableState

  private var frontend: Frontend? = null
  private var presence: Job? = null
  private var loading: Job? = null
  private var failures = 0
  private var foreground = true
  private var stalled = false

  private var candidates = emptyList<Rendition>()
  private var support = emptyMap<String, Support>()
  private val failed = mutableSetOf<String>()
  private var mainFailure: Phrase? = null
  /** The size the video shows at, and the largest it has for the stream playing; null before any. */
  private var size: Viewport? = null
  private val viewport = MutableStateFlow<Viewport?>(null)
  private var assessing: Job? = null
  private var growing: Job? = null

  private var captionChoice =
    prefs.getString(CAPTIONS, null)?.let { name -> CaptionKind.entries.find { it.name == name } }
  /** The kinds the playlist declared when the player read it. */
  private var loadedKinds = emptyList<CaptionKind>()
  private var watchingCaptions: Job? = null
  private var connecting: Job? = null

  val player: ExoPlayer =
    ExoPlayer.Builder(context)
      .setMediaSourceFactory(HlsMediaSource.Factory(OkHttpDataSource.Factory(http)))
      .setAudioAttributes(
        AudioAttributes.Builder()
          .setUsage(C.USAGE_MEDIA)
          .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
          .build(),
        true,
      )
      .setHandleAudioBecomingNoisy(true)
      .build()

  init {
    scope.launch {
      caster.state.collect { cast ->
        val was = state.value.casting
        mutableState.update { it.copy(cast = cast) }
        if (state.value.casting && !was) halt() else if (was && !state.value.casting) load()
      }
    }
    selectCaptions()
    player.volume = if (state.value.muted) 0f else 1f
    player.addListener(
      object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) {
          mutableState.update { it.copy(playing = player.isPlaying, paused = !player.playWhenReady) }
        }

        override fun onVideoSizeChanged(size: VideoSize) {
          if (size.width > 0 && size.height > 0) {
            val ratio = size.width * size.pixelWidthHeightRatio / size.height
            mutableState.update { it.copy(aspectRatio = ratio) }
          }
        }

        override fun onIsPlayingChanged(isPlaying: Boolean) {
          if (!isPlaying) return
          failures = 0
          if (stalled) {
            stalled = false
            catchUp()
          }
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
          when (playbackState) {
            Player.STATE_BUFFERING -> stalled = true
            Player.STATE_ENDED -> awaitRestart()
            else -> {}
          }
        }

        override fun onTracksChanged(tracks: Tracks) {
          // One past what its decoder promises is tried, and often plays.
          if (tracks.containsType(C.TRACK_TYPE_VIDEO) && !tracks.isTypeSupported(C.TRACK_TYPE_VIDEO, true)) {
            fail(Phrase(R.string.player_noDecoder))
          }
          selectCaptions()
        }

        override fun onCues(group: CueGroup) = mutableState.update { it.copy(cues = group.cues) }

        override fun onPlayerError(error: PlaybackException) {
          if (error.errorCode == PlaybackException.ERROR_CODE_BEHIND_LIVE_WINDOW) {
            player.seekToDefaultPosition()
            player.prepare()
          } else if (++failures > (if (playing()?.main == false) MAX_TRIAL_FAILURES else MAX_FAILURES)) {
            fail(Phrase.Quote(error.cause?.message ?: error.errorCodeName))
          } else {
            load((1 shl (failures - 1)).seconds.inWholeMilliseconds)
          }
        }
      }
    )
  }

  fun open(frontend: Frontend, source: DirectoryItem) {
    if (state.value.source?.item?.listing == source.item.listing && state.value.failure == null) return
    close()
    this.frontend = frontend
    mutableState.value = PlayerState(source = source, muted = state.value.muted, cast = caster.state.value)
    val listing = source.item.listing ?: return
    presence = scope.launch { attend(frontend, source.network.key, listing) }
    if (listing.media == null) return
    player.playWhenReady = true
    assess(renditionCandidates(listing.media, source.item.snippet))
  }

  fun close() {
    presence?.cancel()
    assessing?.cancel()
    growing?.cancel()
    connecting?.cancel()
    halt()
    player.clearMediaItems()
    candidates = emptyList()
    failed.clear()
    mainFailure = null
    viewport.value = size
    mutableState.value = PlayerState(muted = state.value.muted, cast = caster.state.value)
  }

  fun togglePlaying() {
    player.playWhenReady = !player.playWhenReady
    if (player.playWhenReady) catchUp()
  }

  fun toggleMuted() {
    val muted = !state.value.muted
    player.volume = if (muted) 0f else 1f
    prefs.edit().putBoolean(MUTED, muted).apply()
    mutableState.update { it.copy(muted = muted) }
  }

  /** Stops fetching the stream while the app is off screen, and rejoins it live. */
  fun setForeground(value: Boolean) {
    if (foreground == value) return
    foreground = value
    if (value) load() else halt()
  }

  fun release() {
    close()
    player.release()
  }

  private fun load(delayMs: Long = 0) {
    val source = state.value.source ?: return
    val rendition = playing() ?: return
    val frontend = frontend ?: return
    if (!foreground || state.value.casting || state.value.failure != null) return
    loading?.cancel()
    loading = scope.launch {
      delay(delayMs)
      val url =
        try {
          openHls(frontend, source, rendition)
        } catch (e: IOException) {
          return@launch fail(e.phrase(R.string.chat_refused))
        } catch (_: TimeoutCancellationException) {
          return@launch giveUp(Phrase(R.string.chat_noAnswer))
        }
      loadedKinds = fetch(url)?.let(::captionKinds).orEmpty()
      mutableState.update { it.copy(captionKinds = loadedKinds) }
      selectCaptions()
      watchCaptions(url)
      player.setMediaItem(liveItem(url))
      player.prepare()
    }
  }

  private suspend fun openHls(frontend: Frontend, source: DirectoryItem, rendition: Rendition): String {
    val req = HLSEgressOpenStreamRequest(rendition.swarmUri, listOf(source.network.key), rendition.mimeType)
    return frontend.hlsEgress.openStream(req, 15.seconds).playlist_url
  }

  /** Stops playing here, for [load] to start again. */
  private fun halt() {
    loading?.cancel()
    watchingCaptions?.cancel()
    failures = 0
    player.stop()
  }

  /** Takes what [listings] now say of the stream playing. A stream that left them keeps its renditions. */
  fun update(listings: List<DirectoryItem>) {
    val source = state.value.source ?: return
    val media = source.item.listing?.media ?: return
    val now = listings.find { it.network.id == source.network.id && it.item.listing?.media == media } ?: return
    val snippet = now.item.snippet ?: return
    val renditions = renditionCandidates(media, snippet)
    if (renditions != candidates) assess(renditions)
  }

  /** Sets the size the video shows at. The choice goes by the largest, so a player that shrinks keeps its rendition. */
  override fun setViewport(width: Int, height: Int) {
    size = Viewport(width, height)
    growing?.cancel()
    val largest = viewport.value
    if (largest == null) {
      viewport.value = size
    } else if (width > largest.width || height > largest.height) {
      growing = scope.launch {
        delay(RESIZE_SETTLE_MS)
        viewport.value = Viewport(maxOf(width, largest.width), maxOf(height, largest.height))
        if (state.value.quality != null) choose()
      }
    }
  }

  /** Plays the rendition named, or with null the player's choice. */
  override fun pickQuality(id: String?) {
    mutableState.update { it.copy(pickedQuality = id) }
    choose()
  }

  private fun assess(renditions: List<Rendition>) {
    candidates = renditions
    assessing?.cancel()
    assessing = scope.launch {
      support = emptyMap()
      if (renditions.size > 1) {
        support = withContext(Dispatchers.Default) { renditions.associate { it.id to decoderSupport(context, it) } }
        withTimeoutOrNull(SIZE_WAIT_MS) { viewport.first { it != null } }
      }
      choose()
    }
  }

  private fun playing() = candidates.find { it.id == state.value.quality }

  /** Plays the best rendition that hasn't failed, if it isn't already, or says why none can. */
  private fun choose() {
    val pool = candidates.filter { it.id !in failed }
    val ranked = rankRenditions(pool, support, viewport.value ?: Viewport())
    val picked = ranked.find { it.id == state.value.pickedQuality }
    val next = picked ?: ranked.firstOrNull() ?: return giveUp(mainFailure ?: return)
    val was = state.value.quality
    val options =
      ranked.sortedWith(
        compareByDescending<Rendition> { it.shortSide }.thenByDescending { it.frameRate }.thenBy { !it.main }
      )
    mutableState.update {
      it.copy(qualities = if (options.size > 1) options else emptyList(), quality = next.id, pickedQuality = picked?.id)
    }
    if (next.id != was) {
      failures = 0
      load()
    }
  }

  /** Turns captions off, or to the next kind the stream has. */
  override fun cycleCaptions() {
    captionChoice = nextCaptions(state.value.captions, state.value.captionKinds)
    prefs.edit().putString(CAPTIONS, captionChoice?.name).apply()
    selectCaptions()
  }

  private fun selectCaptions() {
    val shown = shownCaptions(captionChoice, state.value.captionKinds)
    mutableState.update { it.copy(captions = shown) }
    val track =
      player.currentTracks.groups.find { group ->
        val format = group.mediaTrackGroup.getFormat(0)
        val inVideo = MimeTypes.APPLICATION_CEA608 in listOf(format.sampleMimeType, format.codecs)
        group.type == C.TRACK_TYPE_TEXT && inVideo == (shown == CaptionKind.Captions)
      }
    val selection = player.trackSelectionParameters.buildUpon().clearOverridesOfType(C.TRACK_TYPE_TEXT)
    selection.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, shown == null || track == null)
    if (shown != null && track != null) {
      selection.setOverrideForType(TrackSelectionOverride(track.mediaTrackGroup, 0))
    }
    player.trackSelectionParameters = selection.build()
    // The player reads what a stream has once, as it opens.
    if (shown != null && shown !in loadedKinds) load()
  }

  /** Finds the kinds of captions that come after the stream opened at [url]. */
  private fun watchCaptions(url: String) {
    watchingCaptions?.cancel()
    watchingCaptions = scope.launch {
      while (state.value.captionKinds.size < CaptionKind.entries.size) {
        delay(CAPTIONS_POLL_MS)
        val kinds = fetch(url)?.let(::captionKinds) ?: continue
        if (kinds == state.value.captionKinds) continue
        mutableState.update { it.copy(captionKinds = kinds) }
        selectCaptions()
      }
    }
  }

  /** Looks for devices to cast to while the viewer picks one. */
  override fun searchDevices(active: Boolean) = caster.search(active)

  /** Plays the stream on [device], or where the last cast went on. */
  override fun cast(device: CastDevice?) {
    val source = state.value.source ?: return
    val frontend = frontend ?: return
    // The listing's own rendition, H.264, is what every receiver plays.
    val main = candidates.find { it.main } ?: return
    connecting?.cancel()
    connecting = scope.launch {
      mutableState.update { it.copy(castConnecting = true, castError = null) }
      val error =
        try {
          val url = openHls(frontend, source, main)
          if (reachable(url)) caster.cast(device, main.swarmUri, url, source.item.snippet?.title.orEmpty())
          else Phrase(R.string.player_castUnreachable, "host" to Uri.parse(url).authority.orEmpty())
        } catch (_: IOException) {
          Phrase(R.string.player_castUnserved)
        } catch (_: TimeoutCancellationException) {
          Phrase(R.string.chat_noAnswer)
        } finally {
          mutableState.update { it.copy(castConnecting = false) }
        }
      mutableState.update { it.copy(castError = error) }
      delay(CAST_ERROR_MS)
      mutableState.update { it.copy(castError = null) }
    }
  }

  override fun stopCasting() = caster.stop()

  // The stream's audio is never resampled to hold its latency: the change of
  // tempo is audible in music.
  private fun liveItem(url: String) =
    MediaItem.Builder()
      .setUri(url)
      .setMimeType("application/x-mpegURL")
      .setLiveConfiguration(
        MediaItem.LiveConfiguration.Builder().setMinPlaybackSpeed(1f).setMaxPlaybackSpeed(1f).build()
      )
      .build()

  /**
   * Returns to live once far behind it. The lag is of media:
   * [Player.getCurrentLiveOffset] is of the clock, and counts an outage of
   * the stream for good.
   */
  private fun catchUp() {
    if (player.currentTimeline.isEmpty) return
    val window = player.currentTimeline.getWindow(player.currentMediaItemIndex, Timeline.Window())
    if (window.isLive && window.defaultPositionMs - player.currentPosition > MAX_LAG_MS) {
      player.seekToDefaultPosition()
    }
  }

  /**
   * The node ends a stream's playlist when its publisher leaves, and takes
   * the end off when it returns. Preparing an ended playlist would replay
   * its last segments, so this waits for the end to go.
   */
  private fun awaitRestart() {
    val playlist = (player.currentManifest as? HlsManifest)?.mediaPlaylist?.baseUri ?: return
    loading?.cancel()
    loading = scope.launch {
      while (true) {
        delay(RESTART_POLL_MS)
        // Null once the node no longer serves the playlist: it opens anew.
        if (fetch(playlist)?.contains("#EXT-X-ENDLIST") != true) {
          load()
          return@launch
        }
      }
    }
  }

  private suspend fun fetch(url: String): String? =
    withContext(Dispatchers.IO) {
      try {
        http.newCall(Request.Builder().url(url).build()).execute().use {
          if (it.isSuccessful) it.body.string() else null
        }
      } catch (_: IOException) {
        null
      }
    }

  /** Counts the profile among [listing]'s viewers until cancelled. An embed is listed by who watches it. */
  private suspend fun attend(frontend: Frontend, key: ByteString, listing: Listing) {
    val embed = listing.embed != null
    val id =
      try {
        if (embed) frontend.directory.publish(FrontendPublishRequest(key, listing)).id
        else frontend.directory.join(FrontendJoinRequest(key, ListingQuery(listing = listing))).id
      } catch (_: IOException) {
        return
      } catch (_: TimeoutCancellationException) {
        return
      }
    try {
      awaitCancellation()
    } finally {
      withContext(NonCancellable) {
        try {
          if (embed) frontend.directory.unpublish(FrontendUnpublishRequest(key, id))
          else frontend.directory.part(FrontendPartRequest(key, id))
        } catch (_: IOException) {} catch (_: TimeoutCancellationException) {}
      }
    }
  }

  /** Leaves the rendition playing out of the choice. */
  private fun fail(why: Phrase) {
    val rendition = playing() ?: return giveUp(why)
    failed += rendition.id
    if (rendition.main) mainFailure = why
    choose()
  }

  private fun giveUp(why: Phrase) {
    halt()
    mutableState.update { it.copy(failure = why, playing = false) }
  }

  private companion object {
    const val MUTED = "muted"
    const val CAPTIONS = "captions"
    const val MAX_FAILURES = 5
    const val MAX_TRIAL_FAILURES = 2
    const val SIZE_WAIT_MS = 1_000L
    const val RESIZE_SETTLE_MS = 1_000L
    const val CAPTIONS_POLL_MS = 10_000L
    const val CAST_ERROR_MS = 6_000L
    const val RESTART_POLL_MS = 2_000L
    const val MAX_LAG_MS = 6_000L
  }
}
