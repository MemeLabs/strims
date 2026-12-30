// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.os.Looper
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
    run(30_000)
    assertEquals(1, opened.size)
    assertNull(player.state.value.failure)
    player.update(listOf(item))
    run(1_000)
    assertEquals(1, opened.size)
    script = {}
    player.update(emptyList())
    player.update(listOf(item))
    await("another call") { opened.size == 2 }
    run(1_000)
    assertFalse(player.state.value.ended)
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
