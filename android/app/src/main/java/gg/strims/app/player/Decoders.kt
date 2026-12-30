// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.mediacodec.MediaCodecUtil

/** What this device's decoders make of [rendition]. The first call is slow: it lists them. */
fun decoderSupport(context: Context, rendition: Rendition): Support {
  val mime = MimeTypes.getMediaMimeType(rendition.video) ?: return Support(rendition.main)
  val format =
    Format.Builder()
      .setSampleMimeType(mime)
      .setCodecs(rendition.video)
      .setWidth(rendition.width.takeIf { it > 0 } ?: Format.NO_VALUE)
      .setHeight(rendition.height.takeIf { it > 0 } ?: Format.NO_VALUE)
      .setFrameRate(rendition.frameRate.takeIf { it > 0 }?.toFloat() ?: Format.NO_VALUE.toFloat())
      .build()
  val decoders =
    try {
      MediaCodecUtil.getDecoderInfos(mime, false, false).filter { it.isFormatSupported(context, format) }
    } catch (_: MediaCodecUtil.DecoderQueryException) {
      emptyList()
    }
  return Support(rendition.main || decoders.isNotEmpty(), decoders.any { it.hardwareAccelerated })
}
