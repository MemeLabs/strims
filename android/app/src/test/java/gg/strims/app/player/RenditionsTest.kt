// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingRendition
import gg.strims.network.v1.directory.ListingSnippet
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val UNITS = "video/x.strims-units"
private const val H264 = "$UNITS;codecs=\"avc1.640028,mp4a.40.2\""
private const val HEVC = "$UNITS;codecs=\"hvc1.1.6.L123.B0,opus\""

private fun uri(id: String) = "magnet:?xt=urn:ppspp:$id&x.im=3"

private fun listed(id: String, mime: String = H264, width: Int = 1280, height: Int = 720, rate: Double = 30.0) =
  ListingRendition(mime_type = mime, swarm_uri = uri(id), width = width, height = height, frame_rate = rate)

private fun rendition(id: String, side: Int, codec: String = "avc1.64001f", rate: Double = 30.0, main: Boolean = false) =
  Rendition(uri(id), H264, codec, side * 16 / 9, side, rate, main = main)

class RenditionsTest {
  private val media = Listing.Media(mime_type = H264, swarm_uri = uri("main"))

  private fun ids(vararg renditions: ListingRendition) =
    renditionCandidates(media, ListingSnippet(renditions = renditions.toList())).map { it.id.substringAfterLast(':') }

  @Test
  fun `a stream of one is the listing's own`() {
    assertEquals(listOf("main"), renditionCandidates(media, null).map { it.id.substringAfterLast(':') })
    assertEquals(listOf("main"), ids())
  }

  @Test
  fun `the listing's own is known by its swarm, or added`() {
    assertEquals(listOf("main", "b"), ids(listed("main"), listed("b")))
    assertEquals(listOf("a", "b", "main"), ids(listed("a"), listed("b")))
    val renamed = listed("main").copy(swarm_uri = "magnet:?xt=urn:ppspp:main&other=1")
    val own = renditionCandidates(media, ListingSnippet(renditions = listOf(renamed))).single()
    assertTrue(own.main)
    assertEquals(media.swarm_uri, own.swarmUri)
  }

  @Test
  fun `renditions that can't be ranked are left out`() =
    assertEquals(
      listOf("main", "ok"),
      ids(
        listed("main"),
        listed("sizeless", width = 0),
        listed("format", "video/mp4;codecs=\"avc1.64001f\""),
        listed("codec", "$UNITS;codecs=\"vp09.00.10.08\""),
        listed("two", "$UNITS;codecs=\"avc1.64001f,hvc1.1.6.L123.B0\""),
        listed("silent", "$UNITS;codecs=\"opus\""),
        listed("ok", HEVC),
        listed("ok", HEVC),
      ),
    )

  @Test
  fun `at most 16 are offered, the listing's own among them`() {
    val ids = ids(*Array(40) { listed("r$it") })
    assertEquals(16, ids.size)
    assertEquals("main", ids.last())
  }

  @Test
  fun `labels name the shorter side, a high frame rate and the codec`() {
    assertEquals("1080p60 HEVC", rendition("a", 1080, "hvc1.1.6.L123.B0", 59.94).label)
    assertEquals("720p H.264", rendition("a", 720).label)
    assertEquals("?p AV1", Rendition(uri("a"), "", "av01.0.08M.08").label)
  }

  private val main = rendition("main", 1080, rate = 60.0, main = true)
  private val hevc = rendition("hevc", 1080, "hvc1.1.6.L123.B0", 60.0)
  private val p720 = rendition("720", 720)
  private val p480 = rendition("480", 480)
  private val all = listOf(main, hevc, p720, p480)

  private fun best(viewport: Viewport, support: (Rendition) -> Support) =
    rankRenditions(all, all.associate { it.id to support(it) }, viewport).first()

  @Test
  fun `the smallest that fills the player comes first, and none over 720 while one is left`() {
    val hardware = { _: Rendition -> Support(supported = true, hardware = true) }
    assertEquals(p480, best(Viewport(800, 450), hardware))
    assertEquals(p720, best(Viewport(1080, 607), hardware))
    assertEquals(p720, best(Viewport(3000, 1400), hardware))
    assertEquals(p720, best(Viewport(), hardware))
  }

  @Test
  fun `hardware decoding comes before fit, and what can't play is left out`() {
    assertEquals(hevc, best(Viewport(800, 450)) { Support(supported = true, hardware = it == hevc) })
    assertEquals(listOf(main), rankRenditions(all, emptyMap(), Viewport(800, 450)))
  }

  @Test
  fun `hardware prefers the newer codec, software the cheaper`() {
    val pair = listOf(main, hevc)
    val hard = pair.associate { it.id to Support(supported = true, hardware = true) }
    assertEquals(hevc, rankRenditions(pair, hard, Viewport()).first())
    val soft = pair.associate { it.id to Support(supported = true) }
    assertEquals(main, rankRenditions(pair, soft, Viewport()).first())
  }

  @Test
  fun `captions go off, then to each kind the stream has`() {
    val both = CaptionKind.entries
    assertEquals(CaptionKind.Subtitles, nextCaptions(null, both))
    assertEquals(CaptionKind.Captions, nextCaptions(CaptionKind.Subtitles, both))
    assertEquals(null, nextCaptions(CaptionKind.Captions, both))
    assertEquals(CaptionKind.Captions, shownCaptions(CaptionKind.Subtitles, listOf(CaptionKind.Captions)))
    assertEquals(null, shownCaptions(null, both))
    assertEquals(null, shownCaptions(CaptionKind.Captions, emptyList()))
  }

  @Test
  fun `another device can't fetch from this one's loopback address`() {
    assertTrue(reachable("http://192.168.1.4:8082/hls"))
    assertTrue(reachable("https://hls.strims.gg/x"))
    for (url in listOf("http://127.0.0.1:8082/x", "http://localhost/x", "http://[::1]:80/x", "ftp://a.b/x", "nonsense")) {
      assertFalse(url, reachable(url))
    }
  }
}
