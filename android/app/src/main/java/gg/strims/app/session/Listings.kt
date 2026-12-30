// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.FrontendWatchListingsResponse.Event
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem

data class NetworkListings(val network: Network, val listings: Map<Long, NetworkListingsItem>)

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
fun ListingsMap.shown(): List<NetworkListingsItem> =
  values
    .flatMap { it.listings.values }
    .filter { it.listing?.media != null || it.listing?.embed != null }
    .sortedWith(compareByDescending<NetworkListingsItem> { it.user_count }.thenBy { it.id })
