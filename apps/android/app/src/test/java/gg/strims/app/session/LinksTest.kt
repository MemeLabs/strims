// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LinksTest {
  // Its base64 has the characters the two alphabets differ in.
  private val key = ByteArray(32) { (0xfb + it * 3).toByte() }.toByteString()
  private val code = key.base64Url().trimEnd('=')
  private val swarm = "magnet:?xt=urn:ppspp:MC4CAQ&x.im=2"
  private val query = "swarmUri=magnet%3A%3Fxt%3Durn%3Appspp%3AMC4CAQ%26x.im%3D2&mimeType=video%2Fmp4%3Bcodecs%3D%22avc1%22"
  private val media = Listing(media = Listing.Media(mime_type = "video/mp4;codecs=\"avc1\"", swarm_uri = swarm))

  @Test
  fun `the web's pages open, by its address or the app's scheme`() {
    for (base in listOf("https://strims.example", "strims://strims.example", "STRIMS://", "http://10.0.0.1:8080")) {
      assertEquals(Link.Directory(key), parseLink("$base/directory/$code"))
      assertEquals(Link.Stream(key, media), parseLink("$base/player/$code?$query"))
      assertEquals(Link.Stream(key, media), parseLink("$base/watch/$code?$query"))
      assertEquals(
        Link.Stream(key, Listing(embed = Embed(Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD, "1960356700", mapOf("t" to "2m5s")))),
        parseLink("$base/embed/twitch-vod/1960356700?k=$code&t=2m5s&autoplay=1"),
      )
    }
  }

  @Test
  fun `an invite names the server that has it`() {
    fun server(url: String) = (parseLink(url) as Link.Invite).server.run { "$scheme $host $port" }
    assertEquals("https next.strims.gg 443", server("strims://next.strims.gg/invite/bhPfc3a9"))
    assertEquals("http 10.0.0.1 8080", server("http://10.0.0.1:8080/invite/bhPfc3a9/"))
    assertNull(parseLink("strims:///invite/bhPfc3a9"))
    // The host shown to the user would be taken for the name before the @.
    assertNull(parseLink("https://next.strims.gg@evil.example/invite/bhPfc3a9"))
    assertNull(parseLink("https://next.strims.gg/invite/a%2Fb"))
  }

  @Test
  fun `a link that isn't the web's is refused`() {
    val bad =
      listOf(
        "",
        "strims",
        "strims://",
        "javascript://next.strims.gg/directory/$code",
        "https://strims.example/",
        "https://strims.example/settings/networks",
        "https://strims.example/directory/",
        "https://strims.example/directory/not+a*key",
        "https://strims.example/directory/$code/more",
        "https://strims.example/player/$code",
        "https://strims.example/player/$code?swarmUri=https%3A%2F%2Fevil.example%2Fx",
        "https://strims.example/player/$code?$query%0Ax",
        "https://strims.example/player/$code?swarmUri=magnet%3A%3Fxt%3Durn%3Appspp%3A" + "A".repeat(3000),
        "https://strims.example/embed/vimeo/abc?k=$code",
        "https://strims.example/embed/youtube/..%2Fabc?k=$code",
        "https://strims.example/embed/youtube/abc",
        "https://strims.example/directory/$code?" + "x".repeat(9000),
      )
    for (url in bad) assertNull(url, parseLink(url))
  }

  private val joined = JoinedNetwork(7, key, "Retro Games", 3)
  private val networks = NetworksState(mapOf(7L to joined))
  private val network = Network(7, "Retro Games", key)

  @Test
  fun `a link waits for the network and the listing a sign-in brings`() = runBlocking {
    val item = NetworkListingsItem(id = 4, listing = media.copy(media = media.media!!.copy(mime_type = "video/webm")))
    val target =
      findLink(
        Link.Stream(key, media),
        flow {
          emit(NetworksState())
          delay(50)
          emit(networks)
        },
        flow {
          emit(emptyMap())
          delay(50)
          emit(mapOf(7L to NetworkListings(network, mapOf(4L to item))))
        },
      )
    assertEquals(LinkTarget.Stream(DirectoryItem(network, item), true), target)
    assertEquals(LinkTarget.Directory(7), findLink(Link.Directory(key), flowOf(networks)))
  }

  @Test
  fun `a stream no directory lists, or in another network's, isn't taken for a listed one`() = runBlocking {
    val item = NetworkListingsItem(id = 4, listing = media)
    val elsewhere = mapOf(8L to NetworkListings(Network(8), mapOf(4L to item)))
    val target =
      findLink(Link.Stream(key, media), flowOf(networks), MutableStateFlow(elsewhere), 1.seconds, 50.milliseconds)
    assertEquals(LinkTarget.Stream(DirectoryItem(network, NetworkListingsItem(listing = media)), false), target)
    val other = MutableStateFlow(NetworksState())
    assertEquals(LinkTarget.NotMember, findLink(Link.Directory(key), other, 50.milliseconds))
  }
}
