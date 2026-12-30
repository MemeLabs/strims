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
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import gg.strims.app.chat.frameAt
import coil3.compose.AsyncImage
import gg.strims.app.chat.restingFrame
import gg.strims.app.chat.sprite
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteFileType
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

/** What a room's server says of an emote's size and data isn't to be trusted. */
private const val MAX_SIDE = 1024f
private const val MAX_PIXELS = 8L shl 20

/** The size an emote, or one frame of a sprite, shows at. */
fun Emote.displaySize(density: Float): DpSize {
  val image = imageFor(density) ?: return DpSize.Zero
  val width = image.width / (sprite?.frame_count ?: 1)
  val side = { pixels: Int -> (pixels.toFloat() / image.pixelsPerDp).coerceIn(0f, MAX_SIDE).dp }
  return DpSize(side(width), side(image.height))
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
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        val pixels = options.outWidth.toLong() * options.outHeight
        options.inJustDecodeBounds = false
        options.inSampleSize = 1
        while (pixels / options.inSampleSize / options.inSampleSize > MAX_PIXELS) options.inSampleSize *= 2
        val sheet = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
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
  if (image.file_type == EmoteFileType.FILE_TYPE_GIF && sprite == null) {
    val data = remember(image) { image.data_.toByteArray() }
    val size = modifier.size(emote.displaySize(density))
    return AsyncImage(data, emote.name, size, contentScale = ContentScale.FillBounds)
  }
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
