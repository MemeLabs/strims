// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ParsableByteArray
import java.io.File
import kotlin.random.Random
import okio.Buffer
import okio.ByteString
import okio.ByteString.Companion.decodeHex
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class UnitDemuxerTest {
  /** What the demuxer gave, as text: `V` and `A` samples at their milliseconds, with `*` a keyframe. */
  private val out = mutableListOf<String>()
  private val formats = mutableListOf<Pair<Format?, Format?>>()
  private val samples = mutableListOf<ByteArray>()

  private val demuxer =
    UnitDemuxer(
      object : UnitDemuxer.Output {
        override fun onFormats(video: Format?, audio: Format?) {
          formats += video to audio
        }

        override fun onSample(video: Boolean, timeUs: Long, keyframe: Boolean, data: ByteArray) {
          out += "${if (video) "V" else "A"}${timeUs / 1000}${if (video && keyframe) "*" else ""}"
          samples += data
        }

        override fun onSubtitles(timeUs: Long, durationUs: Long, text: String) {
          out += "S${timeUs / 1000}+${durationUs / 1000} $text"
        }

        override fun onCaptions(timeUs: Long, sei: ParsableByteArray) {
          out += "C${timeUs / 1000}"
        }

        override fun onDiscontinuity() {
          out += "gap"
        }

        override fun onEnd() {
          out += "end"
        }
      }
    )

  /** The vectors that pin the format (crates/strims-video). */
  private val golden =
    generateSequence(File("").absoluteFile) { it.parentFile }
      .map { File(it, "crates/strims-video/golden/units.txt") }
      .first { it.exists() }
      .readLines()

  private fun vector(start: String) = golden.first { it.startsWith(start) }.substringAfterLast("hex=").decodeHex()

  private val avc = golden.first { it.startsWith("tracks ") }.substringAfter("avcc=").substringBefore(' ').decodeHex()
  private val aac = "1190".decodeHex()

  private fun push(record: ByteString) = demuxer.push(record, end = true, discontinuity = false)

  private fun Buffer.varint(value: Long): Buffer {
    var v = value
    while (v and 0x7f.inv() != 0L) {
      writeByte((v and 0x7f or 0x80).toInt())
      v = v ushr 7
    }
    return writeByte(v.toInt())
  }

  private fun Buffer.zigzag(value: Long) = varint((value shl 1) xor (value shr 63))

  private fun Buffer.sized(bytes: Buffer) = varint(bytes.size).also { it.writeAll(bytes) }

  private fun configs(video: Long? = 0, audio: Long? = 0, version: Long = 0): ByteString {
    val record = Buffer().writeByte(1).varint(0).varint(0)
    fun track(id: Long, seq: Long, entry: String, rate: Long, config: ByteString) {
      val head = Buffer().varint(id).varint(version).varint(seq).writeUtf8(entry).varint(rate)
      record.sized(head.sized(Buffer().write(config)))
    }
    if (video != null) track(1, video, "avc1", 1000, avc)
    if (audio != null) track(2, audio, "mp4a", 1000, aac)
    return record.readByteString()
  }

  private fun unit(track: Long, seq: Long, ms: Long, key: Boolean = false, data: String = "00000002651a", version: Long = 0) =
    Buffer()
      .writeByte(2)
      .varint(0)
      .sized(Buffer().varint(track).writeByte(if (key) 1 else 0).varint(seq).varint(version).zigzag(ms).zigzag(0).zigzag(0))
      .write(data.decodeHex())
      .readByteString()

  private fun video(seq: Long, ms: Long, key: Boolean = false, data: String = "00000002651a") =
    push(unit(1, seq, ms, key, data))

  private fun audio(seq: Long, ms: Long) = push(unit(2, seq, ms, true, "01"))

  private fun taken() = out.toList().also { out.clear() }

  @Test
  fun `the format's vectors read`() {
    push(vector("configs tracks=vat"))
    val (video, audio) = formats.single()
    assertEquals(listOf(640, 360, "avc1.64001F"), video!!.run { listOf(width, height, codecs) })
    assertEquals(listOf(2, 48_000), audio!!.run { listOf(channelCount, sampleRate) })
    push(vector("configs tracks=ha"))
    assertEquals(listOf(1280, 720, MimeTypes.VIDEO_H265), formats.last().first!!.run { listOf(width, height, sampleMimeType) })
    push(vector("configs tracks=xo"))
    assertEquals(MimeTypes.VIDEO_AV1, formats.last().first!!.sampleMimeType)
    assertEquals(listOf(MimeTypes.AUDIO_OPUS, 2), formats.last().second!!.run { listOf(sampleMimeType, channelCount) })
    push(vector("end "))
    assertEquals(listOf("end"), taken())
  }

  @Test
  fun `a record comes in pieces, and one cut short is dropped`() {
    push(configs())
    val unit = unit(1, 0, 0, key = true)
    demuxer.push(unit.substring(0, 5), end = false, discontinuity = false)
    demuxer.push(unit.substring(5), end = true, discontinuity = false)
    assertEquals(listOf("V0*"), taken())
    assertArrayEquals("00000001651a".decodeHex().toByteArray(), samples.single())
    demuxer.push(unit(1, 1, 40).substring(0, 5), end = false, discontinuity = false)
    demuxer.push(unit(1, 2, 80, key = true), end = true, discontinuity = true)
    assertEquals(listOf("gap", "V80*"), taken())
  }

  @Test
  fun `playback starts at a keyframe, and starts there again after a loss`() {
    push(configs(video = 10, audio = 20))
    video(10, 5_000)
    audio(20, 5_000)
    video(11, 5_040, key = true)
    audio(21, 5_020)
    audio(22, 5_041)
    video(12, 5_080)
    video(14, 5_160)
    video(15, 5_200)
    video(16, 5_240, key = true)
    video(15, 5_200)
    assertEquals(listOf("V0*", "A1", "V40", "V200*"), taken())
  }

  @Test
  fun `a new session goes on where the last one ended`() {
    push(configs(audio = null))
    video(0, 90_000, key = true)
    video(1, 90_040)
    push(vector("end "))
    push(configs(audio = null))
    video(0, 0, key = true)
    video(1, 40)
    assertEquals(listOf("V0*", "V40", "end", "gap", "V80*", "V120"), taken())
    // Without a new session, times that go back are a fault.
    video(2, 10, key = true)
    assertEquals(emptyList<String>(), taken())
  }

  @Test
  fun `silence stands in for audio that doesn't come`() {
    push(configs())
    video(0, 0, key = true)
    audio(0, 0)
    // Two of the frames that would be between.
    audio(3, 64)
    assertEquals(listOf("V0*", "A0", "A21", "A42", "A64"), taken())
    for (i in 1L..12) video(i, i * 40)
    val filled = taken().filter { it.startsWith("A") }.map { it.drop(1).toLong() }
    assertEquals(85L, filled.first())
    assertTrue("$filled", filled.last() in 230..280)
    assertTrue(filled.zipWithNext().all { (a, b) -> b - a in 21..22 })
    // Late audio is where the silence is already.
    audio(4, 100)
    audio(5, 400)
    val late = taken()
    assertEquals("A400", late.last())
    assertTrue("$late", late.size > 1)
    // A long hole stays one.
    audio(6, 9_000)
    assertEquals(listOf("A9000"), taken())
  }

  @Test
  fun `captions are found in the video, and padding isn't one`() {
    push(configs(audio = null))
    fun sei(pair: String) = "0000001106040db50031474139340341fffc${pair}80"
    video(0, 0, key = true, data = sei("8080"))
    assertEquals(listOf("V0*"), taken())
    video(1, 40, data = sei("9420"))
    assertEquals(setOf("C40", "V40"), taken().toSet())
  }

  @Test
  fun `subtitles repeated for those who join show once`() {
    push(vector("configs tracks=vat"))
    push(unit(1, 0, 0, key = true))
    fun cue(seq: Long, ms: Long, continues: Boolean, lasts: Long, text: String) {
      val body = Buffer().sized(Buffer().writeByte(if (continues) 1 else 0).varint(lasts)).writeUtf8(text)
      push(unit(3, seq, ms, true, body.readByteString().hex()))
    }
    taken()
    cue(7, 0, false, 2_000, "one")
    cue(8, 1_000, true, 1_000, "one")
    cue(9, 1_500, false, 100, "two")
    cue(10, 3_000, true, 500, "three")
    cue(11, 3_100, false, 0, "")
    assertEquals(listOf("S0+2000 one", "S1500+800 two", "S3000+500 three", "S3100+800 "), taken())
  }

  @Test
  fun `no bytes break it`() {
    val random = Random(1)
    val good = listOf(configs(), unit(1, 0, 0, key = true), unit(2, 0, 0), vector("configs tracks=vat"), vector("configs tracks=xo"))
    repeat(20_000) {
      val bytes = good.random(random).toByteArray()
      repeat(random.nextInt(4)) { bytes[random.nextInt(bytes.size)] = random.nextInt().toByte() }
      push(bytes.copyOf(random.nextInt(bytes.size + 1)).toByteString())
    }
    push(configs(version = 9))
    push(unit(1, 0, 0, key = true, version = 9))
    assertTrue(out.last().endsWith("*"))
  }

  @Test
  fun `silent frames are the codec's own`() {
    // Those of crates/strims-video/src/silence_test.rs.
    val aac =
      listOf(
        "00c80007",
        "2064000190000e",
        "00c800010320000c800070",
        "00c800010320000c80000164000380",
        "00c800010320000c800011320000c80007",
        "00c800010320000c800011320000c8000306400038",
        "00c800010320000c800011320000c800012320000c80003064000380",
      )
    for ((i, frame) in aac.withIndex()) {
      assertEquals(frame, aacSilence(i + 1, 1024, 48_000)!!.cover(21_333).single().data.toByteString().hex())
    }
    assertEquals(listOf("fc02fffefc02fffef802fffef8fffe"), opusSilence(4, 2)!!.cover(20_000).map { it.data.toByteString().hex() })
    assertEquals(listOf("fcfffe"), opusSilence(1, 1)!!.cover(20_000).map { it.data.toByteString().hex() })
    assertEquals(listOf(120, 480), opusSilence(1, 0)!!.cover(12_500).map { it.samples })
  }
}
