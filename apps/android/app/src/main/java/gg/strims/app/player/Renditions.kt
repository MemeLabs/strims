// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import kotlin.math.min
import kotlin.math.roundToInt

// Which of a stream's renditions plays, chosen as the web UI's
// src/lib/media/renditions.ts does.

/** One encoding of a listing's stream, in a swarm of its own. Its numbers are 0 when unknown. */
data class Rendition(
  val swarmUri: String,
  val mimeType: String,
  /** Its video codec, as its MIME type names it; empty when unknown. */
  val video: String = "",
  val width: Int = 0,
  val height: Int = 0,
  val frameRate: Double = 0.0,
  val bitrate: Long = 0,
  /** The listing's own swarm: H.264, which every viewer plays. */
  val main: Boolean = false,
) {
  /** Its swarm's id, which names it among the stream's renditions. */
  val id = swarmId(swarmUri)

  val shortSide
    get() = min(width, height)

  /** Its shorter side, its frame rate above 30, and its codec, such as "1080p60 HEVC". */
  val label: String
    get() {
      val rate = frameRate.roundToInt()
      val side = if (shortSide > 0) "$shortSide" else "?"
      return "${side}p${if (rate > 30) "$rate" else ""} ${codecFamily(video)?.label ?: video}".trim()
    }
}

/** The video codecs ranked. */
enum class CodecFamily(val label: String, private val entries: List<String>) {
  H264("H.264", listOf("avc1.", "avc3.")),
  Hevc("HEVC", listOf("hvc1.", "hev1.")),
  Av1("AV1", listOf("av01."));

  fun names(codec: String) = entries.any { codec.startsWith(it, ignoreCase = true) }
}

fun codecFamily(codec: String): CodecFamily? = CodecFamily.entries.find { it.names(codec) }

/** A swarm URI's swarm id, its magnet URI's xt, or the URI itself when it names none. */
fun swarmId(uri: String): String = Regex("[?&]xt=([^&#]+)").find(uri)?.let { it.groupValues[1] } ?: uri

private const val UNITS = "video/x.strims-units"
private const val MAX_CANDIDATES = 16
private const val MAX_CODEC_LEN = 64
private const val MAX_SIDE = 16384
private const val MAX_FRAME_RATE = 1000.0
private const val PORTABLE_MAX_SIDE = 720
private const val FIT_SLACK = 0.05

private val codecName = Regex("[A-Za-z0-9.]+")
private val audioCodec = Regex("mp4a\\.[0-9a-f.]+|opus", RegexOption.IGNORE_CASE)
private val codecsParameter = Regex(";\\s*codecs\\s*=\\s*(?:\"([^\"]*)\"|([^;\\s]*))", RegexOption.IGNORE_CASE)

/** Whether a stream of type [mime] carries the one format the player reads. */
internal fun isUnits(mime: String) = mime.substringBefore(';').trim().equals(UNITS, ignoreCase = true)

/** A stream's video codec, empty for audio alone; null for a format or codec this choice doesn't know. */
private fun unitsVideo(mime: String): String? {
  if (!isUnits(mime)) return null
  val list = codecsParameter.find(mime)?.run { groupValues[1] + groupValues[2] } ?: return null
  val (video, others) =
    list.split(',').map { it.trim() }.filter { it.isNotEmpty() }.partition { codecFamily(it) != null }
  if ((video + others).any { it.length > MAX_CODEC_LEN || !codecName.matches(it) }) return null
  if (video.size > 1 || !others.all(audioCodec::matches)) return null
  return video.firstOrNull().orEmpty()
}

private fun side(n: Int) = if (n in 1..MAX_SIDE) n else 0

/**
 * The renditions a viewer may choose from: [snippet]'s with a known video codec and a picture size, each swarm once,
 * and always the listing's own.
 */
fun renditionCandidates(media: Listing.Media, snippet: ListingSnippet?): List<Rendition> {
  val main = Rendition(media.swarm_uri, media.mime_type, unitsVideo(media.mime_type).orEmpty(), main = true)
  val out = mutableListOf<Rendition>()
  for (r in snippet?.renditions.orEmpty()) {
    if (out.size >= MAX_CANDIDATES - (if (out.any { it.main }) 0 else 1)) break
    val id = swarmId(r.swarm_uri)
    if (r.swarm_uri.isEmpty() || out.any { it.id == id }) continue
    val own = id == main.id
    val video = if (own) main.video else unitsVideo(r.mime_type)
    val width = side(r.width)
    val height = side(r.height)
    if (!own && (video.isNullOrEmpty() || width == 0 || height == 0)) continue
    out +=
      Rendition(
        if (own) main.swarmUri else r.swarm_uri,
        if (own) main.mimeType else r.mime_type,
        video.orEmpty(),
        width,
        height,
        r.frame_rate.takeIf { it > 0 && it <= MAX_FRAME_RATE } ?: 0.0,
        r.bitrate.coerceAtLeast(0),
        own,
      )
  }
  if (out.none { it.main }) {
    out += main.copy(width = side(snippet?.video_width ?: 0), height = side(snippet?.video_height ?: 0))
  }
  return out
}

/** Whether the device plays a rendition, and in hardware. */
data class Support(val supported: Boolean, val hardware: Boolean = false)

/** The player's picture area, in pixels. */
data class Viewport(val width: Int = 0, val height: Int = 0)

/**
 * The order to try [renditions] in, best first: those decoded in hardware, then the smallest that fills [viewport],
 * then the largest, those over [PORTABLE_MAX_SIDE] last. Among equals, hardware takes the higher frame rate, then the
 * newer codec; software takes the codec that costs it least.
 */
fun rankRenditions(
  renditions: List<Rendition>,
  support: Map<String, Support>,
  viewport: Viewport,
): List<Rendition> {
  val pool = renditions.filter { it.main || support[it.id]?.supported == true }
  val largest = pool.filter { it.shortSide > 0 }.maxByOrNull { it.shortSide }
  fun hardware(r: Rendition) = support[r.id]?.hardware == true
  fun sized(r: Rendition) = if (r.shortSide > 0) r else largest
  fun short(r: Rendition) = sized(r)?.shortSide ?: Int.MAX_VALUE
  fun fit(r: Rendition): Int {
    val size = sized(r)
    return when {
      short(r) > PORTABLE_MAX_SIDE -> 2
      size != null &&
        viewport.width > 0 &&
        viewport.height > 0 &&
        min(viewport.width.toDouble() / size.width, viewport.height.toDouble() / size.height) <= 1 + FIT_SLACK -> 0
      else -> 1
    }
  }
  fun cost(r: Rendition) = codecFamily(r.video)?.ordinal ?: CodecFamily.entries.size
  fun age(r: Rendition) = codecFamily(r.video)?.let { -it.ordinal } ?: 1
  return pool.sortedWith(
    compareBy<Rendition> { !hardware(it) }
      .thenBy(::fit)
      .thenBy { if (fit(it) == 1) -short(it) else short(it) }
      .thenBy { if (hardware(it)) 0 else cost(it) }
      .thenByDescending { it.frameRate }
      .thenBy { if (hardware(it)) age(it) else 0 }
      .thenByDescending { it.bitrate }
      .thenBy { it.main }
  )
}
