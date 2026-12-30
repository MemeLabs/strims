// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.os.Handler
import android.os.SystemClock
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.TrackGroup
import androidx.media3.common.text.Cue
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.Util
import androidx.media3.datasource.TransferListener
import androidx.media3.decoder.DecoderInputBuffer
import androidx.media3.exoplayer.FormatHolder
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.LoadingInfo
import androidx.media3.exoplayer.SeekParameters
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.BaseMediaSource
import androidx.media3.exoplayer.source.MediaPeriod
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.SampleQueue
import androidx.media3.exoplayer.source.SampleStream
import androidx.media3.exoplayer.source.SinglePeriodTimeline
import androidx.media3.exoplayer.source.TrackGroupArray
import androidx.media3.exoplayer.trackselection.ExoTrackSelection
import androidx.media3.exoplayer.upstream.Allocator
import androidx.media3.exoplayer.upstream.DefaultAllocator
import androidx.media3.extractor.CeaUtil
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.text.CueEncoder
import gg.strims.video.v1.EgressOpenStreamResponse
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch

/** What a stream's source tells its player, from a thread of its own. */
internal sealed interface EgressEvent {
  /** The node reads the stream. */
  data object Opened : EgressEvent

  /** The stream has had captions of a [kind]. */
  data class Captions(val kind: CaptionKind) : EgressEvent

  /** The stream has other tracks than it opened with, which takes another source. */
  data object TracksChanged : EgressEvent

  /** The stream is over: the node gave up on it, or wouldn't open it. */
  data class Closed(val why: IOException) : EgressEvent
}

/** Plays the messages of an Egress OpenStream call, which lasts as long as the player holds the source. */
internal class EgressSource(
  private val item: MediaItem,
  private val stream: Flow<EgressOpenStreamResponse>,
  private val live: LiveEdge,
  private val size: Viewport,
  private val onEvent: (EgressEvent) -> Unit,
) : BaseMediaSource() {
  override fun getMediaItem() = item

  override fun prepareSourceInternal(listener: TransferListener?) =
    refreshSourceInfo(SinglePeriodTimeline(C.TIME_UNSET, false, true, false, null, item))

  override fun maybeThrowSourceInfoRefreshError() {}

  override fun createPeriod(id: MediaSource.MediaPeriodId, allocator: Allocator, startPositionUs: Long): MediaPeriod =
    EgressPeriod(stream, allocator, live, size, onEvent)

  override fun releasePeriod(period: MediaPeriod) = (period as EgressPeriod).release()

  override fun releaseSourceInternal() {}
}

/** The ids of the text tracks' groups. */
internal val CaptionKind.trackId
  get() = name

/**
 * The samples of a stream, held for the renderers. The stream comes at its own pace, never slower for a player that
 * reads slowly or is paused: past [MAX_BEHIND_US] the oldest go, and past [MAX_BYTES] the newest, up to a keyframe.
 */
private class EgressPeriod(
  private val stream: Flow<EgressOpenStreamResponse>,
  private val allocator: Allocator,
  private val live: LiveEdge,
  private val size: Viewport,
  private val onEvent: (EgressEvent) -> Unit,
) : MediaPeriod, UnitDemuxer.Output {
  /** Samples of a [group]: the reader's while [selected]. */
  private class Track(allocator: Allocator, val group: TrackGroup) {
    val queue: SampleQueue = SampleQueue.createWithoutDrm(allocator).apply { format(group.getFormat(0)) }
    val type = group.type
    val text = type == C.TRACK_TYPE_TEXT
    var selected = false

    fun write(timeUs: Long, keyframe: Boolean, data: ByteArray) {
      queue.sampleData(ParsableByteArray(data), data.size)
      queue.sampleMetadata(timeUs, if (keyframe) C.BUFFER_FLAG_KEY_FRAME else 0, data.size, 0, null)
    }
  }

  private inner class Stream(val track: Track) : SampleStream {
    override fun isReady() = track.queue.isReady(false)

    override fun maybeThrowError() {}

    override fun readData(holder: FormatHolder, buffer: DecoderInputBuffer, flags: Int) =
      track.queue.read(holder, buffer, flags, false)

    override fun skipData(positionUs: Long): Int {
      val count = track.queue.getSkipCount(positionUs, false)
      track.queue.skip(count)
      return count
    }
  }

  private val loader = CoroutineScope(Dispatchers.IO.limitedParallelism(1))
  private val demuxer = UnitDemuxer(this)
  private val cues = CueEncoder()

  /** Null until the stream has said its formats. Of a kind each: the video, the audio, and the text. */
  @Volatile private var tracks: List<Track>? = null
  @Volatile private var released = false
  private var changed = false
  @Volatile private var full = false
  private val captioned = mutableSetOf<CaptionKind>()

  private var callback: MediaPeriod.Callback? = null
  private lateinit var player: Handler
  private var loading: Job? = null

  // The player's thread.

  override fun prepare(callback: MediaPeriod.Callback, positionUs: Long) {
    this.callback = callback
    player = Util.createHandlerForCurrentLooper()
    loading = loader.launch {
      try {
        stream.collect(::take)
        throw IOException("the stream ended")
      } catch (e: IOException) {
        onEvent(EgressEvent.Closed(e))
      }
    }
  }

  fun release() {
    released = true
    callback = null
    val loading = loading ?: return
    loading.cancel()
    // It writes to them until then.
    loading.invokeOnCompletion { tracks?.forEach { it.queue.release() } }
  }

  override fun maybeThrowPrepareError() {}

  override fun getTrackGroups() = TrackGroupArray(*tracks.orEmpty().map { it.group }.toTypedArray())

  override fun selectTracks(
    selections: Array<ExoTrackSelection?>,
    mayRetain: BooleanArray,
    streams: Array<SampleStream?>,
    reset: BooleanArray,
    positionUs: Long,
  ): Long {
    for (i in selections.indices) {
      val held = streams[i] as Stream?
      if (held != null && (selections[i] == null || !mayRetain[i])) {
        held.track.selected = false
        streams[i] = null
      }
      val selection = selections[i]
      if (streams[i] != null || selection == null) continue
      val track = tracks.orEmpty().first { it.group == selection.trackGroup }
      track.selected = true
      track.queue.seekTo(positionUs, true)
      streams[i] = Stream(track)
      reset[i] = true
    }
    return positionUs
  }

  override fun discardBuffer(positionUs: Long, toKeyframe: Boolean) {
    val tracks = tracks.orEmpty()
    // Not the end of what can play: a track that stopped would hold the others' samples.
    val newest = tracks.filter { !it.text }.maxOfOrNull { it.queue.largestQueuedTimestampUs } ?: return
    // Full, a paused player would keep the samples before those there was no room for.
    val behind = full || newest > positionUs + MAX_BEHIND_US
    for (track in tracks) {
      // What text shows may have started a while ago.
      val from = if (track.text) positionUs - TEXT_BACK_US else positionUs
      track.queue.discardTo(from, toKeyframe, track.selected)
      if (behind) track.queue.discardTo(newest - KEPT_US, true, false)
    }
  }

  override fun seekToUs(positionUs: Long): Long {
    val tracks = tracks.orEmpty()
    val first = tracks.first().queue.firstTimestampUs
    val to = maxOf(positionUs, first)
    for (track in tracks) track.queue.seekTo(to, true)
    return to
  }

  override fun getAdjustedSeekPositionUs(positionUs: Long, parameters: SeekParameters) = positionUs

  override fun readDiscontinuity() = C.TIME_UNSET

  override fun getBufferedPositionUs(): Long =
    tracks.orEmpty().filter { !it.text }.minOfOrNull { it.queue.largestQueuedTimestampUs }?.coerceAtLeast(0) ?: 0

  override fun getNextLoadPositionUs() = bufferedPositionUs

  override fun continueLoading(info: LoadingInfo) = false

  override fun isLoading() = true

  override fun reevaluateBuffer(positionUs: Long) {}

  // The loader's.

  private fun take(response: EgressOpenStreamResponse) {
    response.open_?.let { onEvent(EgressEvent.Opened) }
    response.error?.let { throw IOException(it.message) }
    val data = response.data_ ?: return
    demuxer.push(data.data_, data.segment_end, data.discontinuity)
  }

  override fun onFormats(video: Format?, audio: Format?) {
    val formats = listOfNotNull(video?.let(::sized), audio)
    if (formats.isEmpty()) return
    val tracks = tracks
    if (tracks != null) {
      val media = tracks.filter { !it.text }
      if (media.map { it.type } == formats.map { MimeTypes.getTrackType(it.sampleMimeType) }) {
        media.zip(formats) { track, format -> track.queue.format(format) }
      } else if (!changed) {
        changed = true
        onEvent(EgressEvent.TracksChanged)
      }
      return
    }
    val text = CaptionKind.entries.map { kind ->
      val type =
        if (kind == CaptionKind.Captions) MimeTypes.APPLICATION_CEA608 else MimeTypes.APPLICATION_MEDIA3_CUES
      val format = Format.Builder().setId(kind.trackId).setSampleMimeType(type)
      if (kind == CaptionKind.Captions) format.setAccessibilityChannel(1)
      else format.setCueReplacementBehavior(Format.CUE_REPLACEMENT_BEHAVIOR_REPLACE)
      format.build()
    }
    this.tracks = (formats + text).mapIndexed { i, format -> Track(allocator, TrackGroup("$i", format)) }
    player.post { callback?.onPrepared(this) }
  }

  /** AV1's config leaves the picture's size to its bitstream, and the listing says it. */
  private fun sized(video: Format) =
    if (video.width > 0 || size.width <= 0) video
    else video.buildUpon().setWidth(size.width).setHeight(size.height).build()

  override fun onSample(video: Boolean, timeUs: Long, keyframe: Boolean, data: ByteArray) {
    val type = if (video) C.TRACK_TYPE_VIDEO else C.TRACK_TYPE_AUDIO
    val track = tracks?.find { it.type == type } ?: return
    if (released || changed) return
    if (allocator.totalBytesAllocated > MAX_BYTES) full = true
    else if (keyframe && (video || tracks.orEmpty().none { it.type == C.TRACK_TYPE_VIDEO })) full = false
    if (full) return
    track.write(timeUs, keyframe, data)
    live.arrive(SystemClock.elapsedRealtime(), Util.usToMs(bufferedPositionUs))
  }

  override fun onSubtitles(timeUs: Long, durationUs: Long, text: String) {
    val shown = if (text.isEmpty()) emptyList() else listOf(Cue.Builder().setText(text).build())
    val track = text(CaptionKind.Subtitles) ?: return
    track.write(timeUs, true, cues.encode(shown, durationUs))
  }

  override fun onCaptions(timeUs: Long, sei: ParsableByteArray) {
    val track = text(CaptionKind.Captions) ?: return
    CeaUtil.consume(timeUs, sei, arrayOf<TrackOutput>(track.queue))
  }

  private fun text(kind: CaptionKind): Track? {
    if (full || released || changed) return null
    if (captioned.add(kind)) onEvent(EgressEvent.Captions(kind))
    return tracks?.find { it.group.getFormat(0).id == kind.trackId }
  }

  override fun onDiscontinuity() = live.relearn()

  override fun onEnd() = live.end()

  private companion object {
    const val MAX_BYTES = 64 * 1024 * 1024
    const val MAX_BEHIND_US = 20_000_000L
    /** Past the most a player stays behind. */
    const val KEPT_US = 5_000_000L
    const val TEXT_BACK_US = 10_000_000L
  }
}

/** Has the player start and resume as [live] says. Loading is the stream's to pace. */
internal class LiveLoadControl(private val live: () -> LiveEdge) : LoadControl {
  private val allocator = DefaultAllocator(true, C.DEFAULT_BUFFER_SEGMENT_SIZE)

  override fun onPrepared(playerId: PlayerId) {}

  override fun onTracksSelected(
    parameters: LoadControl.Parameters,
    groups: TrackGroupArray,
    selections: Array<ExoTrackSelection?>,
  ) {}

  override fun onStopped(playerId: PlayerId) {}

  override fun onReleased(playerId: PlayerId) {}

  override fun getAllocator(playerId: PlayerId) = allocator

  override fun getBackBufferDurationUs(playerId: PlayerId) = 0L

  // A move within a group of pictures decodes from its start.
  override fun retainBackBufferFromKeyframe(playerId: PlayerId) = true

  override fun shouldContinueLoading(parameters: LoadControl.Parameters) = true

  override fun shouldStartPlayback(parameters: LoadControl.Parameters) =
    live().starts(Util.usToMs(parameters.bufferedDurationUs), parameters.rebuffering)
}
