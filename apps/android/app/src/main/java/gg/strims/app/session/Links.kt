// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Listing.Embed.Service
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okio.ByteString
import okio.ByteString.Companion.decodeBase64

/** What a link to a page of the web UI opens. Anyone can make one. */
sealed interface Link {
  data class Directory(val networkKey: ByteString) : Link

  data class Stream(val networkKey: ByteString, val listing: Listing) : Link

  /** An invitation [server] gives for [code]. */
  data class Invite(val server: HttpUrl, val code: String) : Link
}

/** The app's own form of the web UI's links: strims://host/path is https://host/path. */
private const val SCHEME = "strims"
/** The longest a link may be. */
const val MAX_LINK_LENGTH = 8192
private const val MAX_KEY_BYTES = 64

private val embedId = Regex("""[\w-]{1,30}""")
private val embedTime = Regex("""\w{1,20}""")
private val inviteCode = Regex("""[\w-]{1,64}""")
private val swarmUri = Regex("""magnet:\?xt=urn:ppspp:[!-~]{1,2000}""")
private val mimeType = Regex("""(?:video|audio)/[ -~]{1,250}""")

private val services =
  mapOf(
    "angelthump" to Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP,
    "twitch" to Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM,
    "twitch-vod" to Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD,
    "youtube" to Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE,
  )

/** The link [text] is, by the web UI's routes; null for any other. */
fun parseLink(text: String): Link? {
  if (text.length > MAX_LINK_LENGTH) return null
  val scheme = text.substringBefore("://", "").lowercase()
  val rest = text.substringAfter("://")
  val noHost = rest.startsWith('/')
  val url =
    when (scheme) {
      SCHEME -> "https://" + if (noHost) "localhost$rest" else rest
      "http", "https" -> text
      else -> return null
    }.toHttpUrlOrNull() ?: return null
  if (url.username.isNotEmpty() || url.password.isNotEmpty()) return null
  val path = url.pathSegments.dropLastWhile(String::isEmpty)
  return when (path.firstOrNull()) {
    "directory" -> if (path.size == 2) Link.Directory(networkKey(path[1]) ?: return null) else null
    // The watch page's route is of the same form as the player's.
    "player", "watch" -> if (path.size == 2) media(path[1], url) else null
    "embed" -> if (path.size == 3) embed(path[1], path[2], url) else null
    "invite" ->
      if (path.size == 2 && inviteCode.matches(path[1]) && !(scheme == SCHEME && noHost)) Link.Invite(url, path[1])
      else null
    else -> null
  }
}

private fun networkKey(text: String?) = text?.decodeBase64()?.takeIf { it.size in 1..MAX_KEY_BYTES }

private fun media(key: String, url: HttpUrl): Link? {
  val uri = url.queryParameter("swarmUri")?.takeIf(swarmUri::matches) ?: return null
  val mime = url.queryParameter("mimeType").orEmpty()
  if (mime.isNotEmpty() && !mimeType.matches(mime)) return null
  return Link.Stream(networkKey(key) ?: return null, Listing(media = Listing.Media(mime_type = mime, swarm_uri = uri)))
}

private fun embed(slug: String, id: String, url: HttpUrl): Link? {
  val service = services[slug] ?: return null
  if (!embedId.matches(id)) return null
  val at = url.queryParameter("t")?.takeIf(embedTime::matches)
  val embed = Listing.Embed(service, id, if (at == null) emptyMap() else mapOf("t" to at))
  return Link.Stream(networkKey(url.queryParameter("k")) ?: return null, Listing(embed = embed))
}

/** Where a link leads for the profile signed in. */
sealed interface LinkTarget {
  data object NotMember : LinkTarget

  data class Directory(val networkId: Long) : LinkTarget

  /** A stream, which the network's directory may not have. */
  data class Stream(val item: DirectoryItem, val listed: Boolean) : LinkTarget
}

/**
 * Finds what [link] is to. A profile that has just signed in gets its networks and their listings one by one, so
 * each is waited for a while.
 */
suspend fun findLink(
  link: Link.Directory,
  networks: Flow<NetworksState>,
  wait: Duration = NETWORK_WAIT,
): LinkTarget = network(link.networkKey, networks, wait)?.let { LinkTarget.Directory(it.id) } ?: LinkTarget.NotMember

suspend fun findLink(
  link: Link.Stream,
  networks: Flow<NetworksState>,
  listings: Flow<ListingsMap>,
  wait: Duration = NETWORK_WAIT,
  listingWait: Duration = LISTING_WAIT,
): LinkTarget {
  val network = network(link.networkKey, networks, wait) ?: return LinkTarget.NotMember
  val listed =
    withTimeoutOrNull(listingWait) {
      listings
        .mapNotNull { all -> all[network.id]?.let { n -> n.listings.values.find { it.listing.isOf(link.listing) }?.let { DirectoryItem(n.network, it) } } }
        .firstOrNull()
    }
  if (listed != null) return LinkTarget.Stream(listed, true)
  val item = NetworkListingsItem(listing = link.listing)
  return LinkTarget.Stream(DirectoryItem(Network(network.id, network.name, network.key), item), false)
}

private suspend fun network(key: ByteString, networks: Flow<NetworksState>, wait: Duration) =
  withTimeoutOrNull(wait) { networks.mapNotNull { s -> s.networks.values.find { it.key == key } }.firstOrNull() }

/** Whether a listing is of the stream [other] is; a link may leave out the rest. */
private fun Listing?.isOf(other: Listing): Boolean {
  val embed = this?.embed
  val media = this?.media
  return embed != null && embed == other.embed || media != null && media.swarm_uri == other.media?.swarm_uri
}

private val NETWORK_WAIT = 10.seconds
private val LISTING_WAIT = 3.seconds
