// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.FrontendWatchListingsResponse as Response
import gg.strims.network.v1.directory.FrontendWatchListingsResponse.Event
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListings as Change
import gg.strims.network.v1.directory.NetworkListingsItem
import org.junit.Assert.assertEquals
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
}
