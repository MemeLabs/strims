// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.Util
import androidx.media3.container.NalUnitUtil
import java.io.EOFException
import java.math.RoundingMode
import okio.Buffer
import okio.ByteString

/**
 * Turns a stream's Egress messages, records of the unit format (crates/strims-video/src/units), into samples on
 * one timeline that starts at 0 and never goes back. It takes hostile input: a record it can't use is dropped.
 */
internal class UnitDemuxer(private val out: Output) {
  interface Output {
    /** The formats of the tracks the samples after it are of; null for a kind the stream lacks. */
    fun onFormats(video: Format?, audio: Format?)

    /** An access unit of the video or, if not [video], the audio. */
    fun onSample(video: Boolean, timeUs: Long, keyframe: Boolean, data: ByteArray)

    /** Subtitles that show from [timeUs]; empty text ends those before. */
    fun onSubtitles(timeUs: Long, durationUs: Long, text: String)

    /** An SEI message with captions in it, of the frame at [timeUs]. */
    fun onCaptions(timeUs: Long, sei: ParsableByteArray)

    /** Media was lost, or a new session of the publisher's began: arrivals so far say nothing of the later ones. */
    fun onDiscontinuity()

    /** The publisher ended the stream. A later session's samples may follow. */
    fun onEnd()
  }

  private class Track(
    val id: Long,
    val entry: String,
    val timescale: Long,
    val config: ByteString,
    /** Null for a text track. */
    val media: TrackMedia?,
  ) {
    var version = 0L
    var nextSeq = 0L
    /** The decode time of its last unit, as sent. */
    var lastDts: Long? = null
    var awaitingKeyframe = media?.video == true

    fun us(time: Long) = Util.scaleLargeValue(time, C.MICROS_PER_SECOND, timescale, RoundingMode.HALF_EVEN)
  }

  private class AccessUnit(val track: Track, val dts: Long, val pts: Long, val keyframe: Boolean, val data: ByteArray)

  private class Subtitle(val fromUs: Long, val toUs: Long, val text: String)

  private val record = Buffer()
  private var oversize = false
  private var tracks = emptyList<Track>()
  private var video: Track? = null
  private var audio: Track? = null

  /** What moves the publisher's times to the output's; null before the first sample. */
  private var offsetUs: Long? = null
  /** The tracks changed since the session began, so times that go back start another. */
  private var changed = false
  private var ended = false
  /** The output decode time of each track's last unit in the session, by id. */
  private val lastUs = HashMap<Long, Long>()
  private var videoEndUs = 0L
  /** Where the audio ends; null before any. */
  private var audioEndUs: Long? = null

  /** The latest video's decode time, and how far behind it silence stands in for audio that doesn't come. */
  private var videoAtUs: Long? = null
  private var followUs = FOLLOW_US
  /** The end of silence written ahead of the audio. */
  private var silentToUs: Long? = null

  /** The latest subtitles: a group of pictures repeats those showing as it starts. */
  private val subtitles = ArrayDeque<Subtitle>()

  /** Takes a Data message, which ends its record if [end]. */
  fun push(data: ByteString, end: Boolean, discontinuity: Boolean) {
    if (discontinuity) {
      record.clear()
      oversize = false
      out.onDiscontinuity()
    }
    if (record.size + data.size > MAX_RECORD) oversize = true
    if (!oversize) record.write(data)
    if (!end) return
    if (!oversize) {
      try {
        read()
      } catch (_: EOFException) {
        // Cut short.
      } catch (_: RuntimeException) {
        // Malformed, or in a way the codecs' parsers fail on.
      }
    }
    record.clear()
    oversize = false
  }

  private fun read() {
    val kind = record.readByte().toInt()
    record.readVarint() // How far back its group of pictures starts.
    val header = record.readBuffer()
    when (kind) {
      CONFIGS -> readConfigs()
      UNIT -> readUnit(header)?.let(::unit)
      END -> {
        select(emptyList())
        if (offsetUs != null) ended = true
        subtitles.clear()
        out.onEnd()
      }
    }
  }

  private fun readConfigs() {
    val next = mutableListOf<Track>()
    var differ = false
    while (!record.exhausted()) {
      val entry = record.readBuffer()
      val id = entry.readVarint()
      val version = entry.readVarint()
      val seq = entry.readVarint()
      val name = entry.readUtf8(4)
      val timescale = entry.readVarint()
      val config = entry.readBuffer().readByteString()
      if (id !in 1..MAX_U32 || timescale !in 1..MAX_U32 || next.size == MAX_TRACKS || next.any { it.id == id }) {
        throw MalformedException()
      }
      val was = tracks.find { it.id == id }
      val same = was != null && was.entry == name && was.timescale == timescale && was.config == config
      val track =
        if (same) was
        else {
          val media = if (name == TEXT) null else trackMedia(name, config.toByteArray()) ?: continue
          Track(id, name, timescale, config, media)
        }
      val restarted = was != null && seq < was.nextSeq
      if (!same || restarted || version != track.version || seq != track.nextSeq) {
        track.awaitingKeyframe = track.media?.video == true
      }
      if (restarted) track.lastDts = null
      differ = differ || !same || restarted || version != track.version
      track.version = version
      track.nextSeq = seq
      next += track
    }
    if (next.isEmpty()) return
    if (differ || next.size != tracks.size) {
      select(next.sortedBy { it.id })
      changed = true
      out.onFormats(video?.media?.format, audio?.media?.format)
    }
  }

  private fun select(next: List<Track>) {
    tracks = next
    video = next.find { it.media?.video == true }
    audio = next.find { it.media?.video == false }
  }

  /** A unit its track can decode: a video track waits for a keyframe after a loss. */
  private fun readUnit(header: Buffer): AccessUnit? {
    val id = header.readVarint()
    val keyframe = header.readByte().toInt() and KEYFRAME != 0
    val seq = header.readVarint()
    val version = header.readVarint()
    val dts = header.readZigzag()
    val pts = Util.addWithOverflowDefault(dts, header.readZigzag(), 0)
    val track = tracks.find { it.id == id } ?: return null
    if (seq < track.nextSeq) return null
    val isVideo = track.media?.video == true
    if (isVideo && (seq > track.nextSeq || version != track.version)) track.awaitingKeyframe = true
    track.nextSeq = seq + 1
    val last = track.lastDts
    if (version != track.version || (track.awaitingKeyframe && !keyframe)) return null
    if (last != null && dts < last) {
      track.awaitingKeyframe = isVideo
      return null
    }
    track.awaitingKeyframe = false
    track.lastDts = dts
    return AccessUnit(track, dts, pts, keyframe, record.readByteArray())
  }

  private fun unit(unit: AccessUnit) {
    val track = unit.track
    val pts = track.us(unit.pts)
    val dts = track.us(unit.dts)
    var offset = offsetUs
    val last = lastUs[track.id]
    if (offset == null) {
      if (track !== (video ?: audio) || !unit.keyframe) return
      offset = -pts
      changed = false
    } else if (ended || (last != null && dts + offset < last)) {
      // A publisher's new session starts its clock over: it goes on from where the output ends.
      if (!ended && !changed) return
      offset = maxOf(videoEndUs, audioEndUs ?: 0) - pts
      changed = false
      lastUs.clear()
      subtitles.clear()
      out.onDiscontinuity()
    }
    ended = false
    offsetUs = offset
    val timeUs = pts + offset
    val media = track.media
    when {
      media == null -> subtitle(track, timeUs, unit.data)
      timeUs < 0 -> {}
      track === video -> video(media, timeUs, dts + offset, last, unit)
      track === audio -> audio(media, timeUs, unit)
    }
    lastUs[track.id] = dts + offset
  }

  private fun video(media: TrackMedia, timeUs: Long, dtsUs: Long, lastUs: Long?, unit: AccessUnit) {
    var data = unit.data
    if (media.lengthSize > 0) {
      data = annexB(unit.data, media.lengthSize) { sei(media, timeUs, it) } ?: return
    }
    out.onSample(true, timeUs, unit.keyframe, data)
    val lasts = if (lastUs != null && dtsUs > lastUs) dtsUs - lastUs else FRAME_US
    videoEndUs = maxOf(videoEndUs, timeUs + lasts)
    val at = maxOf(videoAtUs ?: dtsUs, dtsUs)
    videoAtUs = at
    val silence = audio?.media?.silence ?: return
    val from = audioEndUs ?: 0
    if (at - followUs > from) fill(silence, from, at - followUs, ahead = true)
  }

  private fun audio(media: TrackMedia, timeUs: Long, unit: AccessUnit) {
    silentToUs?.let { to ->
      if (timeUs < to) {
        val late = (videoAtUs ?: timeUs) - timeUs + FOLLOW_US
        followUs = late.coerceIn(followUs, MAX_FOLLOW_US)
        return
      }
    }
    silentToUs = null
    val end = audioEndUs
    if (end != null && media.silence != null && timeUs > end) fill(media.silence, end, timeUs, ahead = false)
    out.onSample(false, timeUs, true, unit.data)
    audioEndUs = maxOf(audioEndUs ?: 0, timeUs + media.durationUs(unit.data))
  }

  /**
   * Silence for audio that didn't come, for which a player would stop: before the unit after a hole, or [ahead] of
   * any, as the video goes on without it. A long hole stays one, which the player jumps.
   */
  private fun fill(silence: Silence, fromUs: Long, toUs: Long, ahead: Boolean) {
    val gap = toUs - fromUs
    if (gap * 2 < silence.stepUs) return
    var end = toUs
    if (gap <= MAX_SILENCE_US) {
      end = fromUs
      for ((frame, samples) in silence.cover(gap)) {
        out.onSample(false, end, true, frame)
        end += silence.us(samples)
      }
    }
    audioEndUs = end
    if (ahead) silentToUs = end
  }

  private fun sei(media: TrackMedia, timeUs: Long, nal: ByteArray) {
    val hevc = media.hevc
    val type = if (hevc) nal[0].toInt() shr 1 and 0x3f else nal[0].toInt() and 0x1f
    if (type != (if (hevc) HEVC_PREFIX_SEI else AVC_SEI)) return
    val sei = ParsableByteArray(nal, NalUnitUtil.unescapeStream(nal, nal.size))
    if (!hasCaptions(sei.data, sei.limit())) return
    sei.position = if (hevc) 2 else 1
    out.onCaptions(timeUs, sei)
  }

  private fun subtitle(track: Track, timeUs: Long, data: ByteArray) {
    val cue = Buffer().write(data)
    val head = cue.readBuffer()
    val continues = head.readByte().toInt() and CONTINUES != 0
    val lasts = track.us(head.readVarint())
    if (cue.size > MAX_TEXT) return
    val text = cue.readUtf8()
    if (continues && subtitles.any { timeUs in it.fromUs..<it.toUs && it.text == text }) return
    val durationUs = if (continues) lasts else maxOf(lasts, MIN_SUBTITLE_US)
    subtitles += Subtitle(timeUs, Util.addWithOverflowDefault(timeUs, durationUs, Long.MAX_VALUE), text)
    if (subtitles.size > MAX_SUBTITLES) subtitles.removeFirst()
    out.onSubtitles(timeUs, durationUs, text)
  }

  private class MalformedException : RuntimeException()

  private fun Buffer.readVarint(): Long {
    var value = 0L
    for (shift in 0..63 step 7) {
      val b = readByte().toLong()
      value = value or (b and 0x7f shl shift)
      if (b >= 0) return if (value >= 0) value else throw MalformedException()
    }
    throw MalformedException()
  }

  private fun Buffer.readZigzag(): Long {
    var value = 0L
    for (shift in 0..63 step 7) {
      val b = readByte().toLong()
      value = value or (b and 0x7f shl shift)
      if (b >= 0) return (value ushr 1) xor -(value and 1)
    }
    throw MalformedException()
  }

  /** The bytes that follow their length. */
  private fun Buffer.readBuffer(): Buffer {
    val length = readVarint()
    require(length)
    return Buffer().also { it.write(this, length) }
  }

  private companion object {
    const val CONFIGS = 1
    const val UNIT = 2
    const val END = 3
    const val KEYFRAME = 1
    const val CONTINUES = 1
    const val TEXT = "cues"
    const val MAX_RECORD = 8 * 1024 * 1024
    const val MAX_TRACKS = 8
    const val MAX_U32 = 0xffffffffL
    const val MAX_TEXT = 2048
    const val MAX_SUBTITLES = 8
    const val MIN_SUBTITLE_US = 800_000L
    /** What a frame lasts before the stream has shown its rate. */
    const val FRAME_US = 33_333L
    const val AVC_SEI = 6
    const val HEVC_PREFIX_SEI = 39
    // The web's player's (crates/strims-player/src/remux.rs).
    const val MAX_SILENCE_US = 3_000_000L
    const val FOLLOW_US = 200_000L
    const val MAX_FOLLOW_US = 1_000_000L
  }
}

/** A unit's NAL units behind start codes, as decoders take them, each given to [each] too; null for a malformed one. */
private fun annexB(unit: ByteArray, lengthSize: Int, each: (ByteArray) -> Unit): ByteArray? {
  val start = NalUnitUtil.NAL_START_CODE
  val out = Buffer()
  var at = 0
  while (at < unit.size) {
    if (at + lengthSize > unit.size) return null
    var length = 0L
    repeat(lengthSize) { length = length shl 8 or (unit[at++].toLong() and 0xff) }
    if (length > unit.size - at) return null
    if (length == 0L) continue
    val end = at + length.toInt()
    out.write(start).write(unit, at, end - at)
    // Captions come in short messages before the picture.
    if (length in 3..MAX_SEI) each(unit.copyOfRange(at, end))
    at = end
  }
  return out.readByteArray()
}

private const val MAX_SEI = 4096L

/** ATSC A/53's header of a message of captions. */
private val captionHeader = intArrayOf(0xb5, 0x00, 0x31, 0x47, 0x41, 0x39, 0x34, 0x03).map { it.toByte() }

/** Whether an SEI message has CEA-608 bytes of the first field, CC1's, that aren't padding. */
private fun hasCaptions(sei: ByteArray, size: Int): Boolean {
  val at = (0..size - captionHeader.size - 2).find { i -> captionHeader.indices.all { sei[i + it] == captionHeader[it] } }
  val first = (at ?: return false) + captionHeader.size
  val count = sei[first].toInt() and 0x1f
  return (0..<count).any { i ->
    val tuple = first + 2 + 3 * i
    tuple + 2 < size &&
      sei[tuple].toInt() and 0x07 == 0x04 &&
      (sei[tuple + 1].toInt() or sei[tuple + 2].toInt()) and 0x7f != 0
  }
}
