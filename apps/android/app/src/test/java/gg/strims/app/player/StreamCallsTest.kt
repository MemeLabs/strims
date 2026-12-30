// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.graphics.SurfaceTexture
import android.os.Looper
import android.view.Surface
import androidx.media3.test.utils.robolectric.ShadowMediaCodecConfig
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.Phrase
import gg.strims.app.rpc.FrameReader
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.Transport
import gg.strims.app.rpc.writeVarint
import gg.strims.app.session.DirectoryItem
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem
import gg.strims.network.v1.directory.ListingRendition
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.video.v1.EgressOpenStreamRequest
import gg.strims.video.v1.EgressOpenStreamResponse
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import okio.Buffer
import okio.ByteString
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import strims.rpc.Call

/** The calls a player makes of a node that sends what each test says. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class StreamCallsTest {
  @get:Rule val codecs: ShadowMediaCodecConfig = ShadowMediaCodecConfig.withAllDefaultSupportedCodecs()

  /** Answers the calls to open a stream with [script]. */
  private inner class Node(private val listener: Transport.Listener) : Transport {
    private val frames = FrameReader(1 shl 20)

    init {
      listener.onOpen()
    }

    @Synchronized
    override fun send(bytes: ByteString) = frames.push(bytes) {
      val call = Call.ADAPTER.decode(it)
      if (call.method == "strims.video.v1.Egress.OpenStream") {
        opened += call.id
        uris += EgressOpenStreamRequest.ADAPTER.decode(call.argument).swarm_uri
        script(call.id)
      }
      if (call.kind == Call.Kind.CALL_KIND_CANCEL) cancelled += call.parent_id
    }

    fun answer(id: Long, kind: Call.Kind, message: ByteString = ByteString.EMPTY) {
      val bytes = Call.ADAPTER.encode(Call(id = 1, parent_id = id, kind = kind, argument = message))
      val frame = Buffer()
      writeVarint(frame, bytes.size)
      listener.onBytes(frame.write(bytes).readByteString())
    }

    override fun close() {}
  }

  private val uris = CopyOnWriteArrayList<String>()
  private val opened = CopyOnWriteArrayList<Long>()
  private val cancelled: MutableSet<Long> = ConcurrentHashMap.newKeySet()
  private var script: (Long) -> Unit = {}
  private lateinit var node: Node
  private val frontend = Frontend(RpcClient { Node(it).also { made -> node = made } })

  private val scope = CoroutineScope(Dispatchers.Main.immediate + SupervisorJob())
  private val caster =
    object : Caster {
      override val state = MutableStateFlow(CastState())

      override fun search(active: Boolean) {}

      override suspend fun cast(device: CastDevice?, swarmUri: String, url: String, title: String): Phrase? = null

      override fun stop() {}
    }
  private val player = StreamPlayer(ApplicationProvider.getApplicationContext(), scope, caster)

  private val item =
    DirectoryItem(
      Network(id = 1),
      NetworkListingsItem(listing = Listing(media = Listing.Media("video/x.strims-units", "magnet:?xt=urn:ppspp:a"))),
    )

  @After
  fun release() {
    player.release()
    scope.cancel()
  }

  /** Runs the main thread's clock, slowly enough for the player's threads to keep up. */
  private fun run(ms: Long) = repeat((ms / 50).toInt()) { step(50) }

  private fun step(ms: Long) {
    Thread.sleep(5)
    shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS)
  }

  /** As [run], in all but no time of its clock, until [f]. */
  private fun await(what: String, f: () -> Boolean) {
    repeat(2_000) {
      if (f()) return
      step(1)
    }
    error("$what didn't come: $opened, $cancelled, ${player.state.value}")
  }

  private fun send(id: Long, response: EgressOpenStreamResponse) =
    node.answer(id, Call.Kind.CALL_KIND_DEFAULT, response.encodeByteString())

  private fun send(id: Long, record: ByteString) =
    send(id, EgressOpenStreamResponse(data_ = EgressOpenStreamResponse.Data(record, segment_end = true)))

  @Test
  fun `a stream whose tracks keep changing is opened less and less often`() {
    val both = vector("configs tracks=va")
    script = { id ->
      send(id, EgressOpenStreamResponse(open_ = EgressOpenStreamResponse.Open()))
      send(id, videoOf(both))
      send(id, both)
      // Of a call given up already.
      send(id, EgressOpenStreamResponse(error = EgressOpenStreamResponse.Error("gone")))
    }
    player.open(frontend, item)
    await("another call") { opened.size == 2 }
    run(1_000)
    assertEquals(2, opened.size)
    run(60_000)
    assertEquals(6, opened.size)
    assertTrue(player.state.value.failure != null)
  }

  @Test
  fun `an ended stream opens again once it's listed again`() {
    script = { id ->
      send(id, videoOf(vector("configs tracks=va")))
      send(id, vector("end "))
      node.answer(id, Call.Kind.CALL_KIND_CLOSE)
    }
    player.open(frontend, item)
    await("the end") { player.state.value.ended }
    player.update(emptyList())
    run(30_000)
    assertEquals(1, opened.size)
    assertNull(player.state.value.failure)
    script = {}
    player.update(listOf(item))
    await("another call") { opened.size == 2 }
    run(1_000)
    assertFalse(player.state.value.ended)
  }

  @Test
  fun `an ended stream that stays listed opens again, and so does one opened by hand`() {
    script = { id ->
      send(id, vector("end "))
      node.answer(id, Call.Kind.CALL_KIND_CLOSE)
    }
    player.open(frontend, item)
    run(5_000)
    assertEquals(1, opened.size)
    player.open(frontend, item)
    run(5_000)
    assertEquals(2, opened.size)
    run(10_000)
    assertEquals(3, opened.size)
  }

  private fun listed(uri: String, mime: String = "video/x.strims-units", snippet: ListingSnippet? = null) =
    item.copy(item = item.item.copy(listing = Listing(media = Listing.Media(mime, uri)), snippet = snippet))

  @Test
  fun `a stream listed with other swarm options is opened with them`() {
    player.open(frontend, item)
    await("the call") { opened.size == 1 }
    player.update(listOf(listed("magnet:?xt=urn:ppspp:a", "video/x.strims-units;codecs=\"avc1.64001f\"")))
    run(1_000)
    assertEquals(1, opened.size)
    player.update(emptyList())
    val next = listed("magnet:?xt=urn:ppspp:a&x.cps=1")
    player.update(listOf(next))
    await("another") { opened.size == 2 }
    assertEquals("magnet:?xt=urn:ppspp:a&x.cps=1", uris.last())
    player.update(listOf(next))
    run(1_000)
    assertEquals(2, opened.size)
  }

  /** Sends [frames] of a video alone. */
  private fun play(id: Long, frames: Int) {
    send(id, videoOf(vector("configs tracks=va")))
    repeat(frames) { send(id, frame(it, 1_000)) }
  }

  @Test
  fun `a stream that plays for a moment each time is opened less and less often`() {
    script = { play(it, 100) }
    player.open(frontend, item)
    repeat(6) { n ->
      // Each wait twice the last, from a second.
      if (n > 0) run((500L shl n) - 200)
      assertEquals(n, opened.size)
      await("call ${n + 1} to play") { opened.size == n + 1 && player.state.value.playing }
      send(opened.last(), EgressOpenStreamResponse(error = EgressOpenStreamResponse.Error("gone")))
      await("the call's failure") { cancelled.size == n + 1 }
    }
    run(1_000)
    assertEquals(Phrase.Quote("gone"), player.state.value.failure)
  }

  @Test
  fun `a frame of the rendition before says nothing of the next`() {
    val mime = "video/x.strims-units;codecs=\"avc1.64001f\""
    val main = "magnet:?xt=urn:ppspp:a"
    val silent = "magnet:?xt=urn:ppspp:b"
    fun rendition(uri: String, height: Int) =
      ListingRendition(mime_type = mime, swarm_uri = uri, width = height * 16 / 9, height = height)
    val snippet = ListingSnippet(renditions = listOf(rendition(main, 720), rendition(silent, 360)))
    script = { if (uris.last() == main) play(it, 100) }
    player.player.setVideoSurface(Surface(SurfaceTexture(0)))
    player.setViewport(1280, 720)
    player.open(frontend, listed(main, mime, snippet))
    await("the main rendition's formats") { !player.player.currentTracks.isEmpty }
    // The player's threads draw while this one, which hears of it, doesn't run.
    Thread.sleep(500)
    player.pickQuality(swarmId(silent))
    await("the call for it") { uris.last() == silent }
    run(15_000)
    assertEquals(swarmId(main), player.state.value.quality)
  }

  @Test
  fun `leaving a stream or the app closes its call`() {
    player.open(frontend, item)
    await("the call") { opened.size == 1 }
    player.setForeground(false)
    await("its end") { cancelled == opened.toSet() }
    player.setForeground(true)
    await("another") { opened.size == 2 }
    player.close()
    await("its end") { cancelled == opened.toSet() }
    // While it waits to open again.
    script = { id -> send(id, EgressOpenStreamResponse(error = EgressOpenStreamResponse.Error("gone"))) }
    player.open(frontend, item)
    await("the call's failure") { cancelled.size == 3 }
    run(200)
    player.close()
    run(5_000)
    assertEquals(3, opened.size)
  }
}
