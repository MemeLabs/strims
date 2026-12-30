// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.chat.RoomListing
import gg.strims.network.v1.directory.FrontendWatchListingsResponse.Event
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem

data class NetworkListings(val network: Network, val listings: Map<Long, NetworkListingsItem>)

data class DirectoryItem(val network: Network, val item: NetworkListingsItem)

/** A directory watch's listings by network id, then listing id. */
typealias ListingsMap = Map<Long, NetworkListings>

/**
 * The listings after a watch's [events], in order: a change adds or replaces
 * its network's listings, an unpublish drops one, and a user count change
 * updates a listing's count.
 */
fun ListingsMap.fold(events: List<Event>): ListingsMap =
  events.fold(this) { prev, event ->
    val change = event.change?.listings
    val unpublish = event.unpublish
    val count = event.user_count_change
    when {
      change != null -> {
        val network = change.network ?: return@fold prev
        val old = prev[network.id]
        val listings = old?.listings.orEmpty() + change.listings.associateBy { it.id }
        prev + (network.id to NetworkListings(old?.network ?: network, listings))
      }
      unpublish != null -> prev.edit(unpublish.network_id) { it - unpublish.listing_id }
      count != null ->
        prev.edit(count.network_id) { listings ->
          val listing = listings[count.listing_id] ?: return@edit listings
          listings + (listing.id to listing.copy(user_count = count.user_count))
        }
      else -> prev
    }
  }

private fun ListingsMap.edit(
  networkId: Long,
  f: (Map<Long, NetworkListingsItem>) -> Map<Long, NetworkListingsItem>,
): ListingsMap = this[networkId]?.let { this + (networkId to it.copy(listings = f(it.listings))) } ?: this

/** The listings the directory shows: those with media or an embed, the most watched first. */
fun ListingsMap.shown(): List<DirectoryItem> =
  values
    .flatMap { (network, listings) -> listings.values.map { DirectoryItem(network, it) } }
    .filter { (_, it) -> it.listing?.media != null || it.listing?.embed != null }
    .sortedWith(compareByDescending<DirectoryItem> { it.item.user_count }.thenBy { it.item.id })

/** The chat rooms, by network. */
fun ListingsMap.rooms(): List<RoomListing> =
  values.flatMap { (network, listings) ->
    listings.values
      .mapNotNull { item ->
        val chat = item.listing?.chat ?: return@mapNotNull null
        RoomListing(network.id, network.name, network.key, chat.key, chat.name, item.user_count)
      }
      .sortedBy { it.name.lowercase() }
  }

/** Those whose title or channel has [query] in it; none for a blank one. */
fun List<DirectoryItem>.search(query: String): List<DirectoryItem> {
  val text = query.trim()
  if (text.isEmpty()) return emptyList()
  return filter { (_, item) ->
    val snippet = item.snippet ?: return@filter false
    snippet.title.contains(text, ignoreCase = true) || snippet.channel_name.contains(text, ignoreCase = true)
  }
}

private val embedUrl = Regex("""\b(twitch\.tv|angelthump\.com|youtube\.com|youtu\.be)/\S""", RegexOption.IGNORE_CASE)

/** Whether [text] is a link to a stream on one of the services the web embeds. */
fun isEmbedUrl(text: String): Boolean = embedUrl.containsMatchIn(text)
