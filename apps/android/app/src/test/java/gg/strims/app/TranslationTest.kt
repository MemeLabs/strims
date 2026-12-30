// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.app.Application
import android.content.Context
import android.content.res.Configuration
import android.icu.text.MessageFormat
import android.icu.util.ULocale
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.ui.tr
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.xmlpull.v1.XmlPullParser

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class TranslationTest {
  @get:Rule val compose = createAndroidComposeRule<StoryActivity>()

  private val context = ApplicationProvider.getApplicationContext<Context>()

  private val languages =
    context.resources.getXml(R.xml.locales_config).use { xml ->
      generateSequence { xml.next().takeIf { it != XmlPullParser.END_DOCUMENT } }
        .filter { it == XmlPullParser.START_TAG && xml.name == "locale" }
        .map { xml.getAttributeValue("http://schemas.android.com/apk/res/android", "name") }
        .toList()
    }

  private fun read(text: @Composable () -> String): String {
    var read = ""
    compose.runOnUiThread { compose.activity.setContent { read = text() } }
    compose.waitForIdle()
    return read
  }

  @Test
  fun `the system is told every language there is`() =
    assertEquals(setOf("de", "en", "hu", "zh"), languages.toSet())

  @Test
  fun `every translation takes the arguments the English does`() {
    // The libraries' strings are in R.string too.
    val namespaces =
      setOf(
        "common",
        "player",
        "layout",
        "chat",
        "settings",
        "landing",
        "directory",
        "inviteAuth",
        "watch",
        "outdated",
        "addNetwork",
        "broadcast",
      )
    val ids =
      R.string::class.java.fields
        .filter { it.name.substringBefore('_') in namespaces }
        .associate { it.name to it.getInt(null) }
    assertTrue("${ids.size} messages", ids.size > 100)
    fun arguments(language: String): Map<String, Set<String>> {
      val config = Configuration(context.resources.configuration)
      config.setLocale(Locale.forLanguageTag(language))
      val resources = context.createConfigurationContext(config).resources
      return ids.mapValues { (_, id) -> MessageFormat(resources.getString(id), ULocale(language)).argumentNames }
    }
    for (language in languages) assertEquals(language, arguments("en"), arguments(language))
  }

  @Test
  fun `an apostrophe is only an apostrophe`() =
    assertEquals("This stream can't play here.", read { tr(R.string.player_unplayable) })

  @Test
  fun `a count picks its plural`() =
    assertEquals(
      "Bootstrap server, Bootstrap servers",
      read { listOf(1, 2).map { tr(R.string.inviteAuth_bootstrapServers, "count" to it) }.joinToString() },
    )

  @Test
  fun `a phrase reads the phrases in it`() =
    assertEquals(
      "Error deleting lobby: The server couldn't do this.",
      read {
        val what = Phrase(R.string.settings_network_deleteError, "name" to Phrase.Quote("lobby"))
        tr(Phrase(R.string.common_errorDetail, "what" to what, "why" to Phrase(R.string.common_refused)))
      },
    )

  @Test
  @Config(qualifiers = "de")
  fun `an embed is named in the language's own order`() =
    assertEquals(
      "Twitch-Stream einbetten",
      read { tr(R.string.directory_embed, "stream" to tr(R.string.directory_embedType_twitch)) },
    )

  @Test
  @Config(qualifiers = "de")
  fun `a German phone reads German`() =
    assertEquals("Wird auf TV gestreamt", read { tr(R.string.player_castingTo, "device" to "TV") })

  @Test
  @Config(qualifiers = "hu")
  fun `what a language lacks is read in English`() =
    assertEquals("Casting to TV", read { tr(R.string.player_castingTo, "device" to "TV") })
}
