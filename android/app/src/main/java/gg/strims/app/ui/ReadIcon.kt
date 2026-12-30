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
import gg.strims.type.Image
import gg.strims.type.ImageType
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okio.buffer
import okio.ByteString.Companion.toByteString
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

/** The picture at [uri] for an icon: as it is if the web can take it, else scaled down to WebP. */
suspend fun readIcon(context: Context, uri: Uri): Image =
  withContext(Dispatchers.IO) { readSmall(context, uri) ?: scaleDown(context, uri) }

private fun readSmall(context: Context, uri: Uri): Image? {
  val type = types[context.contentResolver.getType(uri)] ?: return null
  val data =
    context.contentResolver.openInputStream(uri)?.source()?.buffer()?.use {
      if (it.request(MAX_BYTES + 1)) null else it.readByteArray()
    } ?: return null
  val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
  BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
  if (bounds.outWidth <= 0) return null
  return Image(type, bounds.outHeight, bounds.outWidth, data.toByteString())
}

private suspend fun scaleDown(context: Context, uri: Uri): Image {
  val request = ImageRequest.Builder(context).data(uri).size(MAX_SIZE).allowHardware(false).build()
  val bitmap =
    context.imageLoader.execute(request).image?.toBitmap() ?: throw IOException("This picture can't be read.")
  val out = ByteArrayOutputStream()
  @Suppress("DEPRECATION") bitmap.compress(Bitmap.CompressFormat.WEBP, 85, out)
  return Image(ImageType.IMAGE_TYPE_WEBP, bitmap.height, bitmap.width, out.toByteArray().toByteString())
}
