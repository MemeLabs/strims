// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import androidx.annotation.StringRes
import gg.strims.app.R
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl

private const val ID = """([\w-]{1,30})"""
private const val AT = """(?:.*?[?&]t=([\w]+))?"""

private val links =
  listOf(
    Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD to """\btwitch\.tv/videos/$ID$AT""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM to """\btwitch\.tv/$ID/?(?:\?.*)?$""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP to """\bangelthump\.com/(?:embed/)?$ID/?$""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP to """\bplayer\.angelthump\.com/.*?[?&]channel=$ID""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE to """\byoutube\.com/watch.*?[?&]v=$ID$AT""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE to """\byoutu\.be/$ID$AT""",
    Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE to """\byoutube\.com/(?:embed|live|shorts)/$ID$AT""",
  )
    .map { (service, pattern) -> service to Regex(pattern) }

/** The stream a link to one of the services the web embeds is to. */
fun parseEmbed(url: String): Embed? =
  links.firstNotNullOfOrNull { (service, pattern) ->
    pattern.find(url.trim())?.let { match ->
      val at = match.groupValues.getOrNull(2).orEmpty()
      Embed(service, match.groupValues[1], if (at.isEmpty()) emptyMap() else mapOf("t" to at))
    }
  }

/** What the embed is, by its service; null for a service the app doesn't know. */
@get:StringRes
val Embed.label: Int?
  get() =
    when (service) {
      Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP -> R.string.directory_embedType_angelThump
      Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM -> R.string.directory_embedType_twitch
      Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD -> R.string.directory_embedType_twitchVod
      Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE -> R.string.directory_embedType_youTube
      Service.DIRECTORY_LISTING_EMBED_SERVICE_UNDEFINED -> null
    }

/** The service's player, for a page on [host]; null for a service the app doesn't know. */
fun Embed.playerUrl(host: String): HttpUrl? {
  val at = query_params["t"]?.let(::parseSeconds)
  return when (service) {
    Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP ->
      url("https://player.angelthump.com/", "channel" to id)
    Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM ->
      url("https://player.twitch.tv/", "channel" to id, "parent" to host)
    Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD ->
      url("https://player.twitch.tv/", "video" to "v$id", "parent" to host, "time" to at?.let { "${it / 3600}h${it / 60 % 60}m${it % 60}s" })
    Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE ->
      url(
        "https://www.youtube-nocookie.com/embed/".toHttpUrl().newBuilder().addPathSegment(id).build().toString(),
        "autoplay" to "1",
        "playsinline" to "1",
        "start" to at?.toString(),
      )
    Service.DIRECTORY_LISTING_EMBED_SERVICE_UNDEFINED -> null
  }
}

private fun url(base: String, vararg params: Pair<String, String?>): HttpUrl =
  base.toHttpUrl().newBuilder().apply {
    for ((name, value) in params) if (value != null) addQueryParameter(name, value)
  }.build()

private val time = Regex("""(?:(\d{1,3})h)?(?:(\d{1,4})m)?(?:(\d{1,6})s?)?""")

/** The seconds in a link's 90, 90s or 1h2m3s. */
private fun parseSeconds(text: String): Int? {
  val (h, m, s) = time.matchEntire(text)?.destructured ?: return null
  return (h.toIntOrNull() ?: 0) * 3600 + (m.toIntOrNull() ?: 0) * 60 + (s.toIntOrNull() ?: 0)
}
