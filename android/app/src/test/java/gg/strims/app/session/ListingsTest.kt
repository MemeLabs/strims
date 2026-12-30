// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.FrontendWatchListingsResponse as Response
import gg.strims.network.v1.directory.FrontendWatchListingsResponse.Event
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListings as Change
import gg.strims.network.v1.directory.NetworkListingsItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ListingsTest {
  private fun item(id: Long, users: Int, listing: Listing = Listing(media = Listing.Media())) =
    NetworkListingsItem(id = id, listing = listing, user_count = users)

  private fun change(vararg items: NetworkListingsItem) =
    Event(change = Response.Change(Change(Network(id = 1), items.toList())))

  @Test
  fun eventsAddReplaceCountAndDropListings() {
    val listings =
      emptyMap<Long, NetworkListings>()
        .fold(listOf(change(item(1, 1), item(2, 2), item(3, 3))))
        .fold(
          listOf(
            change(item(2, 9)),
            Event(user_count_change = Response.UserCountChange(1, 1, 5)),
            Event(unpublish = Response.Unpublish(1, 3)),
            Event(unpublish = Response.Unpublish(7, 1)),
          )
        )
    assertEquals(listOf(2L to 9, 1L to 5), listings.shown().map { (_, it) -> it.id to it.user_count })
  }

  @Test
  fun chatListingsAreNotShown() {
    val chat = item(1, 1, Listing(chat = Listing.Chat()))
    assertEquals(emptyList<Any>(), emptyMap<Long, NetworkListings>().fold(listOf(change(chat))).shown())
  }

  @Test
  fun searchReadsTitlesAndChannelsLiterally() {
    val items =
      listOf("Test (pattern)" to "demo", "Chess" to "Tester", "" to "other").mapIndexed { i, (title, channel) ->
        item(i.toLong(), 0).copy(snippet = ListingSnippet(title = title, channel_name = channel))
      }
    val listings = (items + item(9, 0)).map { DirectoryItem(Network(id = 1), it) }
    fun ids(query: String) = listings.search(query).map { it.item.id }
    assertEquals(listOf(0L, 1L), ids(" test "))
    assertEquals(listOf(0L), ids("(PATTERN)"))
    assertEquals(emptyList<Long>(), ids("."))
    assertEquals(emptyList<Long>(), ids("  "))
  }

  @Test
  fun linksTheWebEmbedsAreTold() {
    val links =
      listOf(
        "https://www.twitch.tv/somechannel",
        "twitch.tv/videos/123",
        "https://player.angelthump.com/?channel=x",
        "https://youtu.be/abc?t=5",
        "https://www.youtube.com/watch?v=abc",
      )
    for (link in links) assertTrue(link, isEmbedUrl(link))
    for (text in listOf("twitch", "twitch.tv", "a youtube.com stream", "https://strims.gg/x")) assertFalse(text, isEmbedUrl(text))
  }
}
