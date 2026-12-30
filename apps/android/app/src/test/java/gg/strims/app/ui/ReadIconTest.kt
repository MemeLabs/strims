// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.app.Application
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.Phrase
import gg.strims.app.PhraseException
import gg.strims.app.R
import gg.strims.type.ImageType
import java.io.File
import kotlinx.coroutines.runBlocking
import okio.ByteString.Companion.decodeBase64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class ReadIconTest {
  private val context = ApplicationProvider.getApplicationContext<Context>()

  /** Serves cache files as pictures of the type that is their extension. */
  class Pictures : ContentProvider() {
    override fun onCreate() = true

    override fun getType(uri: Uri) = "image/${uri.lastPathSegment?.substringAfterLast('.')}"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
      ParcelFileDescriptor.open(
        File(checkNotNull(context).cacheDir, checkNotNull(uri.lastPathSegment)),
        ParcelFileDescriptor.MODE_READ_ONLY,
      )

    override fun query(uri: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?) = null

    override fun insert(uri: Uri, values: ContentValues?) = null

    override fun delete(uri: Uri, s: String?, a: Array<String>?) = 0

    override fun update(uri: Uri, values: ContentValues?, s: String?, a: Array<String>?) = 0
  }

  private fun picture(name: String, bytes: ByteArray): Uri {
    Robolectric.setupContentProvider(Pictures::class.java, "pictures")
    context.cacheDir.resolve(name).writeBytes(bytes)
    return Uri.parse("content://pictures/$name")
  }

  /** Two frames of a pixel. */
  private val animation =
    checkNotNull(
        "R0lGODlhAQABAPAAAP8AAAAA/yH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAAAQABAAACAkQBACH5BAAKAAAALAAAAAABAAEAAAICTAEAOw=="
          .decodeBase64()
      )
      .toByteArray()

  @Test
  fun `a GIF is kept as it is while a record holds it, and never made still`() {
    val large = animation + ByteArray(1024 * 1024)
    val kept = runBlocking { readPicture(context, picture("a.gif", large)) }
    assertEquals(ImageType.IMAGE_TYPE_GIF, kept.type)
    assertEquals(large.size, kept.data_.size)
    val uri = picture("b.gif", animation + ByteArray(4 * 1024 * 1024))
    for (read in listOf(::readPicture, ::readEmote)) {
      val e = assertThrows(PhraseException::class.java) { runBlocking { read(context, uri) } }
      assertEquals(Phrase(R.string.common_imageAnimated), e.phrase)
    }
  }
}
