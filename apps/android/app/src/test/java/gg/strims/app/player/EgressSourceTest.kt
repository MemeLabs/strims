// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.content.Context
import android.os.Looper
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.test.utils.robolectric.ShadowMediaCodecConfig
import androidx.test.core.app.ApplicationProvider
import gg.strims.video.v1.EgressOpenStreamResponse
import java.io.File
import java.util.Collections
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.consumeAsFlow
import kotlinx.coroutines.flow.onCompletion
import kotlinx.coroutines.flow.onEach
import okio.Buffer
import okio.ByteString
import okio.ByteString.Companion.decodeHex
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class EgressSourceTest {
  @get:Rule val codecs: ShadowMediaCodecConfig = ShadowMediaCodecConfig.withAllDefaultSupportedCodecs()

  private val live = LiveEdge()
  private val control = LiveLoadControl { live }
  private val player =
    ExoPlayer.Builder(ApplicationProvider.getApplicationContext<Context>()).setLoadControl(control).build()
  private val stream = Channel<EgressOpenStreamResponse>(Channel.UNLIMITED)
  private val events = Collections.synchronizedList(mutableListOf<EgressEvent>())
  @Volatile private var over = false
  @Volatile private var taken = 0

  @After fun release() = player.release()

  private fun prepare() {
    val messages = stream.consumeAsFlow().onEach { taken++ }.onCompletion { over = true }
    player.setMediaSource(EgressSource(MediaItem.EMPTY, messages, live, Viewport()) { events += it })
    player.prepare()
  }

  private fun await(what: String, f: () -> Boolean) {
    repeat(1_000) {
      if (f()) return
      Thread.sleep(10)
      shadowOf(Looper.getMainLooper()).idleFor(100, TimeUnit.MILLISECONDS)
    }
    error("$what didn't come: ${player.playbackState}, $events")
  }

  private fun send(record: ByteString) {
    stream.trySend(EgressOpenStreamResponse(data_ = EgressOpenStreamResponse.Data(record, segment_end = true)))
  }

  private fun configs(kind: String) =
    generateSequence(File("").absoluteFile) { it.parentFile }
      .map { File(it, "crates/strims-video/golden/units.txt") }
      .first { it.exists() }
      .readLines()
      .first { it.startsWith("configs tracks=$kind ") }
      .substringAfterLast("hex=")
      .decodeHex()

  /** A frame of [size] bytes at [ms], one in 25 a keyframe. */
  private fun frame(n: Int, size: Int): ByteString {
    val header = Buffer().writeByte(1).writeByte(if (n % 25 == 0) 1 else 0)
    fun varint(value: Long) {
      var v = value
      while (v > 0x7f) {
        header.writeByte((v and 0x7f or 0x80).toInt())
        v = v shr 7
      }
      header.writeByte(v.toInt())
    }
    varint(n.toLong())
    varint(0)
    varint(n * 40L * 90 * 2)
    varint(0)
    varint(0)
    val record = Buffer().writeByte(2).writeByte(0).writeByte(header.size.toInt())
    record.writeAll(header)
    record.writeInt(size).writeByte(0x65).write(ByteArray(size - 1))
    return record.readByteString()
  }

  @Test
  fun `a paused player holds the latest of the stream, and lets go of it when stopped`() {
    prepare()
    // The formats of a video alone: the audio's entry is cut off.
    send(videoOnly())
    var n = 0
    repeat(50) { send(frame(n++, 1_000)) }
    await("the stream's formats") { player.bufferedPosition > 1_900 }
    live.tick(LiveEdge.Playback(0, 0, player.bufferedPosition))
    await("the player to join") {
      live.tick(LiveEdge.Playback(android.os.SystemClock.elapsedRealtime(), player.currentPosition, player.bufferedPosition))
      player.playbackState == Player.STATE_READY
    }
    val allocator = control.getAllocator(PlayerId.UNSET)
    // More at once than it holds.
    repeat(1_000) { send(frame(n++, 100_000)) }
    var most = 0
    await("all of it to be taken, and the oldest to go") {
      most = maxOf(most, allocator.totalBytesAllocated)
      taken == n + 1 && allocator.totalBytesAllocated < 25_000_000
    }
    assertTrue(most < 68_000_000)
    // Then half a minute as it's published.
    repeat(30) {
      repeat(25) { send(frame(n++, 100_000)) }
      await("a second of it") { player.bufferedPosition > (n - 2) * 40 }
      assertTrue(allocator.totalBytesAllocated < 68_000_000)
    }
    player.seekTo(player.bufferedPosition - 1_500)
    await("it to play from there") { player.playbackState == Player.STATE_READY }
    assertTrue(player.currentPosition > 70_000)

    player.stop()
    await("the call to close") { over }
    await("the memory back") { allocator.totalBytesAllocated == 0 }
  }

  @Test
  fun `other tracks take another source, and an error ends it`() {
    prepare()
    stream.trySend(EgressOpenStreamResponse(open_ = EgressOpenStreamResponse.Open()))
    send(videoOnly())
    send(frame(0, 100))
    send(configs("va"))
    stream.trySend(EgressOpenStreamResponse(error = EgressOpenStreamResponse.Error("gone")))
    await("the end") { events.size == 3 }
    assertEquals(listOf(EgressEvent.Opened, EgressEvent.TracksChanged), events.take(2))
    assertEquals("gone", (events[2] as EgressEvent.Closed).why.message)
  }

  /** The vectors' H.264 track without their audio: a record's entries run to its end. */
  private fun videoOnly(): ByteString {
    val both = configs("va")
    return both.substring(0, 3 + 1 + both[3].toInt())
  }
}
