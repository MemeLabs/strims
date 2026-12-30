// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import android.media.MediaCodec
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.text.Cue
import androidx.media3.common.text.CueGroup
import androidx.media3.exoplayer.ExoPlayer
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcException
import gg.strims.app.session.DirectoryItem
import gg.strims.app.ui.StreamActions
import gg.strims.network.v1.directory.FrontendJoinRequest
import gg.strims.network.v1.directory.FrontendPartRequest
import gg.strims.network.v1.directory.FrontendPublishRequest
import gg.strims.network.v1.directory.FrontendUnpublishRequest
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingQuery
import gg.strims.video.v1.EgressOpenStreamRequest
import gg.strims.video.v1.HLSEgressCloseStreamRequest
import gg.strims.video.v1.HLSEgressOpenStreamRequest
import gg.strims.video.v1.errors.ErrorCode
import java.io.IOException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okio.ByteString
import okio.ByteString.Companion.decodeHex

data class PlayerState(
  /** The listing playing, as it was when opened. */
  val source: DirectoryItem? = null,
  val playing: Boolean = false,
  /** Paused by the viewer, or by the system for another app's audio. */
  val paused: Boolean = false,
  /** The publisher ended the stream, which plays out. */
  val ended: Boolean = false,
  val muted: Boolean = false,
  val aspectRatio: Float = 16f / 9,
  /** Why the stream can't play; null while it can. */
  val failure: Phrase? = null,
  /** No player plays streams of its format, which [failure] names. */
  val unplayableFormat: Boolean = false,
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
    get() = cast.casting?.let(::swarmId) == swarmId(source?.item?.listing?.media?.swarm_uri ?: return false)
}

/** Plays a listing's stream as the node's Egress sends it. An embed's plays in its service's player instead. */
class StreamPlayer(
  private val context: Context,
  private val scope: CoroutineScope,
  private val caster: Caster,
) : StreamActions {
  private val prefs = context.getSharedPreferences("player", Context.MODE_PRIVATE)

  private val mutableState = MutableStateFlow(PlayerState(muted = prefs.getBoolean(MUTED, false)))
  val state: StateFlow<PlayerState> = mutableState

  private var frontend: Frontend? = null
  private var presence: Job? = null
  private var loading: Job? = null
  /** When the rendition playing failed, of late. */
  private val failures = ArrayDeque<Long>()
  /** The rendition last loaded, as it was then. */
  private var loaded: Rendition? = null
  /** The stream ended and so did its call, which opens again as the listing comes back or if it stays. */
  private var over = false
  private var listed = true
  private var live = LiveEdge()
  /** The player has played since it was last given a stream or a place in it. */
  private var ready = false
  private var foreground = true

  private var candidates = emptyList<Rendition>()
  private var support = emptyMap<String, Support>()
  private val failed = mutableSetOf<String>()
  private val codecFailures = CodecFailures(prefs, Build.FINGERPRINT)
  /** On until the rendition playing has drawn a frame. */
  private var trial: RenditionTrial? = null
  private val confirmed = mutableSetOf<String>()
  private var mainFailure: Phrase? = null
  /** The size the video shows at, and the largest it has for the stream playing; null before any. */
  private var size: Viewport? = null
  private val viewport = MutableStateFlow<Viewport?>(null)
  private var assessing: Job? = null
  private var growing: Job? = null

  private var captionChoice =
    prefs.getString(CAPTIONS, null)?.let { name -> CaptionKind.entries.find { it.name == name } }
  private var connecting: Job? = null

  val player: ExoPlayer =
    ExoPlayer.Builder(context)
      .setLoadControl(LiveLoadControl { live })
      // A stream may be quiet for as long as its publisher is away.
      .setStuckBufferingDetectionTimeoutMs(Int.MAX_VALUE)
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
    setMuted(state.value.muted)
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

        override fun onPlaybackStateChanged(playbackState: Int) {
          if (playbackState == Player.STATE_READY) ready = true
        }

        override fun onRenderedFirstFrame() {
          // One of the source before can come late. The next has no tracks until all of those have.
          if (player.currentTracks.isEmpty) return
          trial = null
          state.value.quality?.let(confirmed::add)
        }

        override fun onTracksChanged(tracks: Tracks) {
          // One past what its decoder promises is tried, and often plays.
          if (tracks.containsType(C.TRACK_TYPE_VIDEO) && !tracks.isTypeSupported(C.TRACK_TYPE_VIDEO, true)) {
            return failCodec(Phrase(R.string.player_noDecoder))
          }
          selectCaptions()
        }

        override fun onCues(group: CueGroup) = mutableState.update { it.copy(cues = group.cues) }

        override fun onPlayerError(error: PlaybackException) {
          val why = Phrase.Quote(error.cause?.message ?: error.errorCodeName)
          val decoding = error.errorCode in DECODING_ERRORS && !decoderWanting(error)
          val most = if (playing()?.main == false) MAX_TRIAL_FAILURES else MAX_FAILURES
          if (trial != null && decoding) failCodec(why) else if (!retry(most)) fail(why)
        }
      }
    )
  }

  fun open(frontend: Frontend, source: DirectoryItem) {
    if (state.value.source?.item?.listing == source.item.listing && state.value.failure == null) {
      if (over) load()
      return
    }
    close()
    this.frontend = frontend
    mutableState.value = PlayerState(source = source, muted = state.value.muted, cast = caster.state.value)
    val listing = source.item.listing ?: return
    listed = true
    over = false
    presence = scope.launch { attend(frontend, source.network.key, listing) }
    if (listing.media == null) return
    player.playWhenReady = true
    if (!isUnits(listing.media.mime_type)) {
      mutableState.update { it.copy(failure = Phrase.Quote(listing.media.mime_type), unplayableFormat = true) }
      return
    }
    assess(renditionCandidates(listing.media, source.item.snippet))
  }

  fun close() {
    presence?.cancel()
    assessing?.cancel()
    growing?.cancel()
    connecting?.cancel()
    // First, as the player's listener would load the stream again.
    candidates = emptyList()
    failed.clear()
    confirmed.clear()
    mainFailure = null
    viewport.value = size
    mutableState.value = PlayerState(muted = state.value.muted, cast = caster.state.value)
    halt()
    player.clearMediaItems()
  }

  fun togglePlaying() {
    player.playWhenReady = !player.playWhenReady
    if (player.playWhenReady) follow()
  }

  fun toggleMuted() {
    val muted = !state.value.muted
    setMuted(muted)
    prefs.edit().putBoolean(MUTED, muted).apply()
    mutableState.update { it.copy(muted = muted) }
  }

  private fun setMuted(muted: Boolean) {
    player.volume = if (muted) 0f else 1f
    // Silent, it leaves other apps' audio playing.
    player.setAudioAttributes(audio, !muted)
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
    caster.release()
  }

  private fun load(delayMs: Long = 0) {
    val source = state.value.source ?: return
    val rendition = playing() ?: return
    val frontend = frontend ?: return
    if (!foreground || state.value.casting || state.value.failure != null) return
    loading?.cancel()
    loaded = rendition
    loading = scope.launch {
      delay(delayMs)
      val live = LiveEdge(live)
      val events = Channel<EgressEvent>(Channel.UNLIMITED)
      val req = EgressOpenStreamRequest(rendition.swarmUri, listOf(source.network.key), rendition.mimeType)
      val item = MediaItem.Builder().setMediaId(rendition.id).build()
      val size = Viewport(rendition.width, rendition.height)
      this@StreamPlayer.live = live
      over = false
      ready = false
      trial = if (rendition.main || rendition.id in confirmed) null else RenditionTrial()
      player.setMediaSource(
        EgressSource(item, frontend.egress.openStream(req), live, size) { events.trySend(it) }
      )
      player.prepare()
      launch {
        while (true) {
          delay(TICK_MS)
          follow()
        }
      }
      val first = withTimeoutOrNull(OPEN_TIMEOUT_MS) { events.receive() }
      if (first != null) handle(first) else if (!retry(MAX_TRIAL_FAILURES)) fail(Phrase(R.string.chat_noAnswer))
      // Those left once this is cancelled are of a stream no longer played.
      while (isActive) handle(events.receive())
    }
  }

  private suspend fun handle(event: EgressEvent) {
    when (event) {
      EgressEvent.Opened -> {}
      // It would find them changed again until the stream's next group of pictures.
      EgressEvent.TracksChanged -> if (!retry(MAX_FAILURES, firstMs = 0)) fail(Phrase(R.string.player_unplayable))
      is EgressEvent.Captions -> {
        mutableState.update { s ->
          s.copy(captionKinds = CaptionKind.entries.filter { it == event.kind || it in s.captionKinds })
        }
        selectCaptions()
      }
      is EgressEvent.Closed -> closed(event.why)
    }
  }

  private suspend fun closed(why: IOException) {
    // Opened again now, it would give what other viewers still hold of its end.
    if (live.over) {
      over = true
      delay(UNLISTED_MS)
      if (listed) load()
      return
    }
    // The node says what passes: those no longer watched make room in a while.
    val passing = why !is RpcException || why.code in PASSING_ERRORS
    if (!passing || !retry(MAX_FAILURES)) fail(why.phrase(R.string.chat_refused))
  }

  /** Keeps the player at its place behind the stream's live edge, and an eye on a rendition not seen to play. */
  private fun follow() {
    if (loading?.isActive != true) return
    val now = SystemClock.elapsedRealtime()
    val playback =
      LiveEdge.Playback(
        now,
        player.currentPosition,
        player.bufferedPosition,
        paused = !player.playWhenReady || player.playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE,
        seeking = !ready,
        waiting = player.playbackState == Player.STATE_BUFFERING,
      )
    mutableState.update { it.copy(ended = live.over) }
    live.tick(playback)?.let {
      ready = false
      player.seekTo(it)
    }
    // Without a surface nothing is drawn.
    if (player.surfaceSize.width == 0) return
    when (trial?.tick(now, player.totalBufferedDuration)) {
      RenditionTrial.Failure.Frames -> failCodec(Phrase(R.string.player_noDecoder))
      RenditionTrial.Failure.Media -> fail(Phrase(R.string.chat_noAnswer))
      null -> {}
    }
  }

  /** Loads again after [firstMs], then a while that doubles each time, unless it failed [most] times of late. */
  private fun retry(most: Int, firstMs: Long = 1_000): Boolean {
    val now = SystemClock.elapsedRealtime()
    failures.removeAll { it <= now - FAILURES_MS }
    if (failures.size >= most) return false
    load(if (failures.isEmpty()) firstMs else 1_000L shl failures.size)
    failures += now
    return true
  }

  /** Has this device's own node stop serving the playlist at [url], which nothing reads. */
  private suspend fun closeHls(frontend: Frontend, url: String) {
    val id = url.toHttpUrlOrNull()?.pathSegments?.dropLast(1)?.lastOrNull()?.decodeHex() ?: return
    try {
      frontend.hlsEgress.closeStream(HLSEgressCloseStreamRequest(id))
    } catch (_: IOException) {} catch (_: TimeoutCancellationException) {}
  }

  /** Tries the stream again after a failure. */
  override fun retry() {
    if (state.value.failure == null || state.value.unplayableFormat) return
    failed.clear()
    mainFailure = null
    mutableState.update { it.copy(failure = null, quality = null) }
    choose()
  }

  private suspend fun openHls(frontend: Frontend, source: DirectoryItem, rendition: Rendition): String {
    val req = HLSEgressOpenStreamRequest(rendition.swarmUri, listOf(source.network.key), rendition.mimeType)
    return frontend.hlsEgress.openStream(req, 15.seconds).playlist_url
  }

  /** Stops playing here, for [load] to start again. */
  private fun halt() {
    loading?.cancel()
    failures.clear()
    trial = null
    player.stop()
  }

  /**
   * Takes what [listings] now say of the stream playing, whose next session may have another format or other swarm
   * options. A stream that left them keeps its renditions.
   */
  fun update(listings: List<DirectoryItem>) {
    val source = state.value.source ?: return
    val id = swarmId(source.item.listing?.media?.swarm_uri ?: return)
    val now = listings.find { item ->
      item.network.id == source.network.id && item.item.listing?.media?.let { swarmId(it.swarm_uri) } == id
    }
    val back = now != null && !listed
    listed = now != null
    val media = now?.item?.listing?.media?.takeIf { isUnits(it.mime_type) } ?: return
    val same = candidates.any { it.main && it.swarmUri == media.swarm_uri && it.mimeType == media.mime_type }
    if (now.item.snippet != null || !same) {
      val renditions = renditionCandidates(media, now.item.snippet)
      if (renditions != candidates) assess(renditions)
    }
    if (back && over) load()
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
        support =
          withContext(Dispatchers.Default) {
            renditions.associate {
              it.id to if (!it.main && codecFailures.has(it.video)) Support(false) else decoderSupport(context, it)
            }
          }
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
      failures.clear()
      live = LiveEdge()
      mutableState.update {
        it.copy(failure = null, unplayableFormat = false, captionKinds = emptyList(), cues = emptyList())
      }
      load()
    } else if (next.swarmUri != loaded?.swarmUri) {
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
        shown != null && group.mediaTrackGroup.getFormat(0).id == shown.trackId
      }
    val selection = player.trackSelectionParameters.buildUpon().clearOverridesOfType(C.TRACK_TYPE_TEXT)
    selection.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, shown == null || track == null)
    if (shown != null && track != null) {
      selection.setOverrideForType(TrackSelectionOverride(track.mediaTrackGroup, 0))
    }
    player.trackSelectionParameters = selection.build()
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
          if (reachable(url)) {
            caster.cast(device, main.swarmUri, url, source.item.snippet?.title.orEmpty())
          } else {
            closeHls(frontend, url)
            Phrase(R.string.player_castUnreachable, "host" to Uri.parse(url).authority.orEmpty())
          }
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

  /** Counts the profile among [listing]'s viewers until cancelled. An embed is listed by who watches it. */
  private suspend fun attend(frontend: Frontend, key: ByteString, listing: Listing) {
    val embed = listing.embed != null
    var joined: Long? = null
    try {
      // Cancelled halfway, it could join with no way to leave.
      withContext(NonCancellable) {
        joined =
          if (embed) frontend.directory.publish(FrontendPublishRequest(key, listing), ATTEND_TIMEOUT).id
          else frontend.directory.join(FrontendJoinRequest(key, ListingQuery(listing = listing)), ATTEND_TIMEOUT).id
      }
      awaitCancellation()
    } catch (_: IOException) {} catch (_: TimeoutCancellationException) {} finally {
      withContext(NonCancellable) {
        val id = joined ?: return@withContext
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

  /** As [fail], for a rendition this device can't decode, whose codec it then does without for a while. */
  private fun failCodec(why: Phrase) {
    playing()?.takeIf { !it.main }?.let { codecFailures.record(it.video) }
    fail(why)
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
    const val CAST_ERROR_MS = 6_000L
    const val OPEN_TIMEOUT_MS = 15_000L
    const val TICK_MS = 200L
    const val FAILURES_MS = 60_000L
    const val UNLISTED_MS = 10_000L
    val DECODING_ERRORS = 4000..4999
    val PASSING_ERRORS =
      listOf(
          ErrorCode.TOO_MANY_SWARMS,
          ErrorCode.TOO_MANY_STREAMS,
          ErrorCode.REOPEN_TOO_SOON,
          ErrorCode.STREAM_CLOSED,
        )
        .map { it.value }
    val ATTEND_TIMEOUT = 15.seconds
    val audio =
      AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build()
  }
}

/** Whether [error] is of a decoder that other apps left no room for, which says nothing of its codec. */
internal fun decoderWanting(error: PlaybackException) =
  error.errorCode == PlaybackException.ERROR_CODE_DECODING_RESOURCES_RECLAIMED ||
    generateSequence(error.cause) { it.cause }
      .filterIsInstance<MediaCodec.CodecException>()
      .any { it.isTransient || it.errorCode == MediaCodec.CodecException.ERROR_INSUFFICIENT_RESOURCE }
