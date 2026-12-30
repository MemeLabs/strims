// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import androidx.media3.common.C
import androidx.media3.common.ColorInfo
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.ParserException
import androidx.media3.common.util.ParsableBitArray
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.container.OpusUtil
import androidx.media3.extractor.AacUtil
import androidx.media3.extractor.Av1Config
import androidx.media3.extractor.AvcConfig
import androidx.media3.extractor.HevcConfig

/** How a track decodes, from its decoder config. */
internal class TrackMedia(
  val format: Format,
  /** The bytes of the lengths before its NAL units; 0 for a codec without. */
  val lengthSize: Int = 0,
  val silence: Silence? = null,
  /** The samples of each of its units; 0 if they say. */
  private val frameSamples: Int = 0,
) {
  val video = MimeTypes.isVideo(format.sampleMimeType)
  val hevc = format.sampleMimeType == MimeTypes.VIDEO_H265

  fun durationUs(unit: ByteArray): Long =
    when {
      frameSamples > 0 -> frameSamples * C.MICROS_PER_SECOND / format.sampleRate
      unit.isEmpty() -> 0
      else -> OpusUtil.getPacketDurationUs(unit)
    }
}

/** What a [config] of sample entry [entry] says; null for one it can't read. */
internal fun trackMedia(entry: String, config: ByteArray): TrackMedia? =
  try {
    when (entry) {
      "avc1" -> avc(AvcConfig.parse(ParsableByteArray(config)))
      "hvc1" -> hevc(HevcConfig.parse(ParsableByteArray(config)))
      "av01" -> av1(config)
      "mp4a" -> aac(config)
      "Opus" -> opus(config)
      else -> null
    }
  } catch (_: ParserException) {
    null
  } catch (_: RuntimeException) {
    // The parsers read past a config cut short.
    null
  }

private fun avc(c: AvcConfig) =
  TrackMedia(
    Format.Builder()
      .setSampleMimeType(MimeTypes.VIDEO_H264)
      .setCodecs(c.codecs)
      .setWidth(c.width)
      .setHeight(c.height)
      .setPixelWidthHeightRatio(c.pixelWidthHeightRatio)
      .setMaxNumReorderSamples(c.maxNumReorderFrames)
      .setColorInfo(color(c.colorSpace, c.colorRange, c.colorTransfer, c.bitdepthLuma, c.bitdepthChroma))
      .setInitializationData(c.initializationData)
      .build(),
    c.nalUnitLengthFieldLength,
  )

private fun hevc(c: HevcConfig) =
  TrackMedia(
    Format.Builder()
      .setSampleMimeType(MimeTypes.VIDEO_H265)
      .setCodecs(c.codecs)
      .setWidth(c.width)
      .setHeight(c.height)
      .setPixelWidthHeightRatio(c.pixelWidthHeightRatio)
      .setMaxNumReorderSamples(c.maxNumReorderPics)
      .setColorInfo(color(c.colorSpace, c.colorRange, c.colorTransfer, c.bitdepthLuma, c.bitdepthChroma))
      .setInitializationData(c.initializationData)
      .build(),
    c.nalUnitLengthFieldLength,
  )

private fun av1(config: ByteArray): TrackMedia? {
  val c = Av1Config.parse(config) ?: return null
  return TrackMedia(
    Format.Builder()
      .setSampleMimeType(MimeTypes.VIDEO_AV1)
      .setCodecs(c.codecs)
      .setColorInfo(color(c.colorSpace, c.colorRange, c.colorTransfer, c.bitdepth, c.bitdepth))
      .setInitializationData(listOf(config))
      .build()
  )
}

private fun color(space: Int, range: Int, transfer: Int, luma: Int, chroma: Int) =
  ColorInfo.Builder()
    .setColorSpace(space)
    .setColorRange(range)
    .setColorTransfer(transfer)
    .setLumaBitdepth(luma)
    .setChromaBitdepth(chroma)
    .build()

private fun aac(config: ByteArray): TrackMedia {
  val c = AacUtil.parseAudioSpecificConfig(config)
  val bits = ParsableBitArray(config)
  val type = bits.readBits(5)
  // Its rate has an escape too, which only odd rates take.
  val plain = type == AacUtil.AUDIO_OBJECT_TYPE_AAC_LC && bits.readBits(4) != 15
  val channels = if (plain) bits.readBits(4) else 0
  val core = if (plain && bits.readBit()) 960 else 1024
  val doubled = type == AacUtil.AUDIO_OBJECT_TYPE_AAC_SBR || type == AacUtil.AUDIO_OBJECT_TYPE_AAC_PS
  return TrackMedia(
    Format.Builder()
      .setSampleMimeType(MimeTypes.AUDIO_AAC)
      .setCodecs(c.codecs)
      .setChannelCount(c.channelCount)
      .setSampleRate(c.sampleRateHz)
      .setInitializationData(listOf(config))
      .build(),
    silence = aacSilence(channels, core, c.sampleRateHz),
    frameSamples = if (doubled) 2 * core else core,
  )
}

private fun opus(head: ByteArray): TrackMedia {
  val channels = OpusUtil.getChannelCount(head)
  val mapped = head[18].toInt() != 0
  return TrackMedia(
    Format.Builder()
      .setSampleMimeType(MimeTypes.AUDIO_OPUS)
      .setChannelCount(channels)
      .setSampleRate(OpusUtil.SAMPLE_RATE)
      .setInitializationData(OpusUtil.buildInitializationData(head))
      .build(),
    silence =
      if (mapped) opusSilence(head[19].toInt() and 0xff, head[20].toInt() and 0xff) else opusSilence(1, channels - 1),
  )
}
