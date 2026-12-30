// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class EmbedsTest {
  private fun player(link: String) = parseEmbed(link)?.playerUrl("app.example")?.toString()

  @Test
  fun linksOpenTheirServicesPlayer() {
    val twitch = "https://player.twitch.tv/?"
    val youtube = "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?autoplay=1&playsinline=1"
    val players =
      mapOf(
        "https://www.twitch.tv/some_channel" to "${twitch}channel=some_channel&parent=app.example",
        " twitch.tv/some_channel/?referrer=x\n" to "${twitch}channel=some_channel&parent=app.example",
        "https://www.twitch.tv/videos/123" to "${twitch}video=v123&parent=app.example",
        "https://www.twitch.tv/videos/123?t=1h2m3s" to "${twitch}video=v123&parent=app.example&time=1h2m3s",
        "https://angelthump.com/chan" to "https://player.angelthump.com/?channel=chan",
        "https://player.angelthump.com/?channel=chan" to "https://player.angelthump.com/?channel=chan",
        "https://www.youtube.com/watch?v=aqz-KE-bpKQ" to youtube,
        "https://m.youtube.com/watch?app=x&v=aqz-KE-bpKQ&t=90s" to "$youtube&start=90",
        "https://youtu.be/aqz-KE-bpKQ?si=abc&t=5" to "$youtube&start=5",
        "https://www.youtube.com/live/aqz-KE-bpKQ?t=1m1s" to "$youtube&start=61",
        "https://youtu.be/aqz-KE-bpKQ?t=soon" to youtube,
      )
    for ((link, url) in players) assertEquals(link, url, player(link))
  }

  @Test
  fun otherTextIsNoLink() {
    for (text in listOf("", "twitch", "twitch.tv", "https://strims.gg/x", "nottwitch.tv/x", "twitch.tv/a/b")) {
      assertNull(text, parseEmbed(text))
    }
  }

  @Test
  fun aPeersListingCantAddToThePlayersUrl() {
    val twitch = Embed(Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM, "a&parent=evil", mapOf("x" to "y"))
    assertEquals("https://player.twitch.tv/?channel=a%26parent%3Devil&parent=app.example", twitch.playerUrl("app.example").toString())
    val youtube = Embed(Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE, "../x?y")
    assertEquals("/embed/..%2Fx%3Fy", youtube.playerUrl("app.example")?.encodedPath)
    assertNull(Embed(id = "x").playerUrl("app.example"))
  }
}
