// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Animatable
import android.net.Uri
import coil3.asDrawable
import coil3.imageLoader
import coil3.request.ImageRequest
import coil3.request.allowHardware
import coil3.size.Precision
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

/** An emote's or a modifier's record holds 4 MiB, all in it included, and so does a chat server's icon. */
private const val MAX_RECORD_BYTES = 4 * 1024 * 1024L - 64 * 1024

/** The picture at [uri] for an icon: as it is if the web can take it, else scaled down to WebP under [maxBytes]. */
suspend fun readIcon(context: Context, uri: Uri, maxBytes: Long = MAX_BYTES): Image =
  withContext(Dispatchers.IO) { readSmall(context, uri, maxBytes, types.values) ?: scaleDown(context, uri, maxBytes) }

/** The picture at [uri] as it is, up to what one of chat's records holds; a larger one scaled down, if it's still. */
suspend fun readPicture(context: Context, uri: Uri): Image =
  withContext(Dispatchers.IO) {
    readSmall(context, uri, MAX_RECORD_BYTES, types.values)?.let { return@withContext it }
    refuseAnimation(context, uri)
    scaleDown(context, uri, MAX_BYTES)
  }

/** The picture at [uri] for an emote: a small enough PNG or GIF as it is, else drawn as a PNG, if it's still. */
suspend fun readEmote(context: Context, uri: Uri): Image =
  withContext(Dispatchers.IO) {
    readSmall(context, uri, MAX_RECORD_BYTES, emoteTypes)?.let { return@withContext it }
    refuseAnimation(context, uri)
    listOf(2048, 1024, MAX_SIZE).firstNotNullOf { size ->
      load(context, uri, size).encode(Bitmap.CompressFormat.PNG, ImageType.IMAGE_TYPE_PNG).takeIf {
        it.data_.size <= MAX_RECORD_BYTES
      }
    }
  }

/** Drawn, an animation would be still. */
private suspend fun refuseAnimation(context: Context, uri: Uri) {
  val gif = context.contentResolver.getType(uri) == "image/gif"
  if (gif || open(context, uri, MAX_SIZE).asDrawable(context.resources) is Animatable) {
    throw PhraseException(Phrase(R.string.common_imageAnimated))
  }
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

/** The picture at [uri], drawn smaller if a side is longer than [size]. */
private suspend fun load(context: Context, uri: Uri, size: Int): Bitmap = open(context, uri, size).toBitmap()

private suspend fun open(context: Context, uri: Uri, size: Int): coil3.Image {
  val request = ImageRequest.Builder(context).data(uri).size(size).precision(Precision.INEXACT).allowHardware(false).build()
  return context.imageLoader.execute(request).image
    ?: throw PhraseException(Phrase(R.string.common_imageUnreadable))
}

private fun Bitmap.encode(format: Bitmap.CompressFormat, type: ImageType): Image {
  val out = ByteArrayOutputStream()
  compress(format, 85, out)
  return Image(type, height, width, out.toByteArray().toByteString())
}
