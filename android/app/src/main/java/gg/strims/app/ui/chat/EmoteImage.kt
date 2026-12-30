// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import gg.strims.app.chat.frameAt
import gg.strims.app.chat.restingFrame
import gg.strims.app.chat.sprite
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okio.ByteString

private val EmoteImage.pixelsPerDp: Int
  get() =
    when (scale) {
      EmoteScale.EMOTE_SCALE_1X -> 1
      EmoteScale.EMOTE_SCALE_2X -> 2
      EmoteScale.EMOTE_SCALE_4X -> 4
    }

/** The smallest of the emote's images as sharp as the screen, else the sharpest. */
private fun Emote.imageFor(density: Float): EmoteImage? =
  images.sortedBy { it.pixelsPerDp }.let { all ->
    all.firstOrNull { it.pixelsPerDp >= density } ?: all.lastOrNull()
  }

/** The size an emote, or one frame of a sprite, shows at. */
fun Emote.displaySize(density: Float): DpSize {
  val image = imageFor(density) ?: return DpSize.Zero
  val width = image.width / (sprite?.frame_count ?: 1)
  return DpSize((width.toFloat() / image.pixelsPerDp).dp, (image.height.toFloat() / image.pixelsPerDp).dp)
}

/**
 * Decoded emotes, by their data and frame count. A sprite's sheet may be
 * wider than a texture can be, so its frames are kept apart.
 */
private object EmoteCache {
  private val frames =
    object : LruCache<Pair<ByteString, Int>, List<ImageBitmap>>(32 shl 20) {
      override fun sizeOf(key: Pair<ByteString, Int>, value: List<ImageBitmap>) =
        value.sumOf { it.width * it.height * 4 }
    }

  fun get(data: ByteString, count: Int): List<ImageBitmap>? = frames.get(data to count)

  suspend fun load(data: ByteString, count: Int): List<ImageBitmap> =
    get(data, count)
      ?: withContext(Dispatchers.Default) {
        val bytes = data.toByteArray()
        val sheet = BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
        val width = (sheet?.width ?: 0) / count
        if (sheet == null || width == 0) return@withContext emptyList()
        List(count) { Bitmap.createBitmap(sheet, it * width, 0, width, sheet.height).asImageBitmap() }
          .also { frames.put(data to count, it) }
      }
}

@Composable
fun EmoteView(emote: Emote, animateForever: Boolean, modifier: Modifier = Modifier) {
  val density = LocalDensity.current.density
  val image = remember(emote, density) { emote.imageFor(density) } ?: return
  val sprite = emote.sprite
  val count = sprite?.frame_count ?: 1
  var frames by remember(image) { mutableStateOf(EmoteCache.get(image.data_, count)) }
  var frame by remember(image) { mutableIntStateOf(0) }
  LaunchedEffect(image, animateForever) {
    val loaded = frames ?: EmoteCache.load(image.data_, count).also { frames = it }
    if (sprite == null || loaded.isEmpty()) return@LaunchedEffect
    val start = withFrameMillis { it }
    while (true) {
      val next = withFrameMillis { sprite.frameAt(it - start, animateForever) }
      frame = next ?: sprite.restingFrame
      if (next == null) break
    }
  }
  Canvas(modifier.size(emote.displaySize(density)).semantics { contentDescription = emote.name }) {
    frames?.getOrNull(frame)?.let {
      drawImage(
        it,
        dstSize = IntSize(size.width.roundToInt(), size.height.roundToInt()),
        filterQuality = FilterQuality.Medium,
      )
    }
  }
}
