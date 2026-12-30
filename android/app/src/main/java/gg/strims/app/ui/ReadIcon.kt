// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import coil3.imageLoader
import coil3.request.ImageRequest
import coil3.request.allowHardware
import coil3.toBitmap
import gg.strims.app.Phrase
import gg.strims.app.PhraseException
import gg.strims.app.R
import gg.strims.type.Image
import gg.strims.type.ImageType
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okio.ByteString.Companion.toByteString
import okio.buffer
import okio.source

private const val MAX_BYTES = 512 * 1024L
private const val MAX_SIZE = 512

private val types =
  mapOf(
    "image/apng" to ImageType.IMAGE_TYPE_APNG,
    "image/avif" to ImageType.IMAGE_TYPE_AVIF,
    "image/gif" to ImageType.IMAGE_TYPE_GIF,
    "image/jpeg" to ImageType.IMAGE_TYPE_JPEG,
    "image/png" to ImageType.IMAGE_TYPE_PNG,
    "image/webp" to ImageType.IMAGE_TYPE_WEBP,
  )

private val emoteTypes = setOf(ImageType.IMAGE_TYPE_PNG, ImageType.IMAGE_TYPE_GIF)

private const val MAX_EMOTE_BYTES = 10 * 1024 * 1024L - 1024

/** The picture at [uri] for an icon: as it is if the web can take it, else scaled down to WebP under [maxBytes]. */
suspend fun readIcon(context: Context, uri: Uri, maxBytes: Long = MAX_BYTES): Image =
  withContext(Dispatchers.IO) { readSmall(context, uri, maxBytes, types.values) ?: scaleDown(context, uri, maxBytes) }

/** The picture at [uri] for an emote, which is a PNG or GIF: as it is, else drawn as a PNG. */
suspend fun readEmote(context: Context, uri: Uri): Image =
  withContext(Dispatchers.IO) {
    readSmall(context, uri, MAX_EMOTE_BYTES, emoteTypes)
      ?: load(context, uri, MAX_SIZE).encode(Bitmap.CompressFormat.PNG, ImageType.IMAGE_TYPE_PNG)
  }

private fun readSmall(context: Context, uri: Uri, maxBytes: Long, allowed: Collection<ImageType>): Image? {
  val type = types[context.contentResolver.getType(uri)]?.takeIf { it in allowed } ?: return null
  val data =
    context.contentResolver.openInputStream(uri)?.source()?.buffer()?.use {
      if (it.request(maxBytes + 1)) null else it.readByteArray()
    } ?: return null
  val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
  BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
  if (bounds.outWidth <= 0) return null
  return Image(type, bounds.outHeight, bounds.outWidth, data.toByteString())
}

private suspend fun scaleDown(context: Context, uri: Uri, maxBytes: Long): Image =
  generateSequence(MAX_SIZE) { it / 2 }
    .takeWhile { it >= 32 }
    .toList()
    .firstNotNullOfOrNull { size ->
      @Suppress("DEPRECATION")
      load(context, uri, size).encode(Bitmap.CompressFormat.WEBP, ImageType.IMAGE_TYPE_WEBP).takeIf {
        it.data_.size <= maxBytes
      }
    } ?: throw PhraseException(Phrase(R.string.common_imageUnshrinkable))

private suspend fun load(context: Context, uri: Uri, size: Int): Bitmap {
  val request = ImageRequest.Builder(context).data(uri).size(size).allowHardware(false).build()
  return context.imageLoader.execute(request).image?.toBitmap()
    ?: throw PhraseException(Phrase(R.string.common_imageUnreadable))
}

private fun Bitmap.encode(format: Bitmap.CompressFormat, type: ImageType): Image {
  val out = ByteArrayOutputStream()
  compress(format, 85, out)
  return Image(type, height, width, out.toByteArray().toByteString())
}
