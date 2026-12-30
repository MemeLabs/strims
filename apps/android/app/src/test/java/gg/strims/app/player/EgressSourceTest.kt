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
import gg.strims.app.rpc.writeVarint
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

  @Test
  fun `a paused player holds the latest of the stream, and lets go of it when stopped`() {
    prepare()
    // The formats of a video alone: the audio's entry is cut off.
    send(videoOf(vector("configs tracks=va")))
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
  fun `a paused player holds the latest of a stream too large to hold much of`() {
    prepare()
    send(videoOf(vector("configs tracks=va")))
    var n = 0
    // 80 Mbit/s: less than its 20 s fill the memory.
    repeat(30) {
      repeat(25) { send(frame(n++, 400_000)) }
      await("a second of it to be taken") { taken == n + 1 }
      shadowOf(Looper.getMainLooper()).idleFor(1_000, TimeUnit.MILLISECONDS)
    }
    // A second that comes while the memory is full is dropped, and the next once there is room isn't.
    await("the latest") {
      val held = player.bufferedPosition > (n - 26) * 40
      if (!held && taken == n + 1) repeat(25) { send(frame(n++, 400_000)) }
      held
    }
    assertTrue(control.getAllocator(PlayerId.UNSET).totalBytesAllocated < 68_000_000)
  }

  @Test
  fun `a track that stopped leaves room for its next samples`() {
    prepare()
    // HE-AAC, which has no silence to stand in for it.
    val audio = "0f020000".decodeHex().toByteArray() + "mp4a".encodeToByteArray() + "80f702042b118800".decodeHex().toByteArray()
    val video = videoOf(vector("configs tracks=va"))
    send(Buffer().write(video).write(audio).readByteString())
    var n = 0
    send(frame(n++, 1_000))
    send(unit(2, 0, 0, true, Buffer().writeByte(1)))
    await("the stream's formats") { player.playbackState == Player.STATE_BUFFERING }
    repeat(1_000) {
      send(frame(n++, 100_000))
      Thread.sleep(1)
    }
    val allocator = control.getAllocator(PlayerId.UNSET)
    await("the oldest video to go") { taken == n + 2 && allocator.totalBytesAllocated < 25_000_000 }
    repeat(25) { send(frame(n++, 1_000)) }
    send(unit(2, 1, n * 40L * 48, true, Buffer().writeByte(1)))
    await("the audio to go on") { player.bufferedPosition > 30_000 }
  }

  @Test
  fun `subtitles far ahead of the video leave it be`() {
    prepare()
    val cues = "0b030000".decodeHex().toByteArray() + "cues".encodeToByteArray() + "90bf0500".decodeHex().toByteArray()
    send(Buffer().write(videoOf(vector("configs tracks=va"))).write(cues).readByteString())
    // A keyframe at 1 s, to which it could drop those before.
    repeat(50) { send(frame(it, 100_000)) }
    send(unit(3, 0, 60_000 * 90, true, Buffer().write("020032".decodeHex()).writeUtf8("later")))
    await("the subtitle") { events.contains(EgressEvent.Captions(CaptionKind.Subtitles)) }
    repeat(50) {
      Thread.sleep(10)
      shadowOf(Looper.getMainLooper()).idleFor(100, TimeUnit.MILLISECONDS)
    }
    assertTrue(control.getAllocator(PlayerId.UNSET).totalBytesAllocated >= 5_000_000)
  }

  @Test
  fun `other tracks take another source, and an error ends it`() {
    prepare()
    stream.trySend(EgressOpenStreamResponse(open_ = EgressOpenStreamResponse.Open()))
    send(videoOf(vector("configs tracks=va")))
    send(frame(0, 100))
    send(vector("configs tracks=va"))
    stream.trySend(EgressOpenStreamResponse(error = EgressOpenStreamResponse.Error("gone")))
    await("the end") { events.size == 3 }
    assertEquals(listOf(EgressEvent.Opened, EgressEvent.TracksChanged), events.take(2))
    assertEquals("gone", (events[2] as EgressEvent.Closed).why.message)
  }
}

/** A unit of [track] at [dts], in its timescale. */
internal fun unit(track: Int, seq: Int, dts: Long, keyframe: Boolean, payload: Buffer): ByteString {
  val header = Buffer().writeByte(track).writeByte(if (keyframe) 1 else 0)
  writeVarint(header, seq)
  header.writeByte(0)
  writeVarint(header, (dts * 2).toInt())
  header.writeByte(0).writeByte(0)
  val record = Buffer().writeByte(2).writeByte(0).writeByte(header.size.toInt())
  record.writeAll(header)
  record.writeAll(payload)
  return record.readByteString()
}

/** A frame of [size] bytes, one in 25 a keyframe, of 40 ms. */
internal fun frame(n: Int, size: Int) =
  unit(1, n, n * 40L * 90, n % 25 == 0, Buffer().writeInt(size).writeByte(0x65).write(ByteArray(size - 1)))

/** The first of the format's vectors that starts with [start]. */
internal fun vector(start: String) =
  generateSequence(File("").absoluteFile) { it.parentFile }
    .map { File(it, "crates/strims-video/golden/units.txt") }
    .first { it.exists() }
    .readLines()
    .first { it.startsWith("$start ") || it.startsWith(start) && start.endsWith(' ') }
    .substringAfterLast("hex=")
    .decodeHex()

/** [configs] with its first track alone: a record's entries run to its end. */
internal fun videoOf(configs: ByteString) = configs.substring(0, 3 + 1 + configs[3].toInt())
