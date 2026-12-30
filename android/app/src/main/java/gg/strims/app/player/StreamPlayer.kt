// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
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
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
)

/** Plays a listing's stream from the node's HLS egress. An embed's plays in its service's player instead. */
class StreamPlayer(context: Context, private val scope: CoroutineScope) {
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
          if (tracks.containsType(C.TRACK_TYPE_VIDEO) && !tracks.isTypeSupported(C.TRACK_TYPE_VIDEO)) {
            fail(Phrase(R.string.player_noDecoder))
          }
        }

        override fun onPlayerError(error: PlaybackException) {
          if (error.errorCode == PlaybackException.ERROR_CODE_BEHIND_LIVE_WINDOW) {
            player.seekToDefaultPosition()
            player.prepare()
          } else if (++failures > MAX_FAILURES) {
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
    mutableState.value = PlayerState(source = source, muted = state.value.muted)
    val listing = source.item.listing ?: return
    presence = scope.launch { attend(frontend, source.network.key, listing) }
    if (listing.media == null) return
    player.playWhenReady = true
    load()
  }

  fun close() {
    presence?.cancel()
    loading?.cancel()
    failures = 0
    player.stop()
    player.clearMediaItems()
    mutableState.value = PlayerState(muted = state.value.muted)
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
    if (value) {
      load()
    } else {
      loading?.cancel()
      player.stop()
    }
  }

  fun release() {
    close()
    player.release()
  }

  private fun load(delayMs: Long = 0) {
    val source = state.value.source ?: return
    val media = source.item.listing?.media ?: return
    val frontend = frontend ?: return
    if (!foreground || state.value.failure != null) return
    loading?.cancel()
    loading = scope.launch {
      delay(delayMs)
      val req =
        HLSEgressOpenStreamRequest(
          swarm_uri = media.swarm_uri,
          mime_type = media.mime_type,
          network_keys = listOf(source.network.key),
        )
      val url =
        try {
          frontend.hlsEgress.openStream(req, 15.seconds).playlist_url
        } catch (e: IOException) {
          return@launch fail(e.phrase(R.string.chat_refused))
        } catch (_: TimeoutCancellationException) {
          return@launch fail(Phrase(R.string.chat_noAnswer))
        }
      player.setMediaItem(liveItem(url))
      player.prepare()
    }
  }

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

  private fun fail(why: Phrase) {
    loading?.cancel()
    player.stop()
    mutableState.update { it.copy(failure = why, playing = false) }
  }

  private companion object {
    const val MUTED = "muted"
    const val MAX_FAILURES = 5
    const val RESTART_POLL_MS = 2_000L
    const val MAX_LAG_MS = 6_000L
  }
}
