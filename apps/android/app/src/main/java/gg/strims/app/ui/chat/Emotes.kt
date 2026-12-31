// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.RememberObserver
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.node.DrawModifierNode
import androidx.compose.ui.node.ModifierNodeElement
import androidx.compose.ui.node.invalidateDraw
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import com.sun.jna.Pointer
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.Topic
import gg.strims.app.node.EmoteGlyph
import gg.strims.app.node.EmoteHost
import gg.strims.app.node.EmoteLayer
import gg.strims.app.node.EmoteLine
import gg.strims.app.node.EmoteLineMetrics
import gg.strims.app.node.EmotePiece
import gg.strims.app.node.EmoteShow
import gg.strims.app.node.EmoteStage
import gg.strims.app.node.EmoteTexture
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.UIConfig
import java.nio.ByteBuffer
import kotlin.concurrent.thread
import kotlin.coroutines.CoroutineContext
import kotlin.math.ceil
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** How many emotes are measured at a time: a frame may have to wait for them. */
private const val MEASURED = 16

/** How far outside an emote's box its modifiers can paint. */
private val REACH = 160.dp

/**
 * The emotes on the screen, which the crate strims-emote-stage styles and animates. It's used on the UI thread, but
 * for the rooms' assets, read in [reading]. Its times are [clock]'s, in ns.
 */
@Stable
class Emotes(
  private val clock: () -> Long = System::nanoTime,
  private val reading: CoroutineContext = Dispatchers.Default,
  drawRate: ULong? = null,
) {
  private val wakes = Channel<Unit>(Channel.CONFLATED)
  private val stage = lazy { EmoteStage(AppHost(wakes), drawRate) }
  private val rooms = HashMap<Topic, EmoteRoom>()
  private val textures = HashMap<ULong, Bitmap>()
  private var layers = emptyMap<ULong, List<EmoteLayer>>()
  internal val surfaces = LinkedHashSet<EmoteSurface>()
  private var closed = false

  /** Whether something lies over all of them, which then stay as they are. */
  var covered by mutableStateOf(false)

  /** The room of [topic], kept until [keep] leaves it out. */
  fun room(topic: Topic): EmoteRoom = rooms.getOrPut(topic) { EmoteRoom(this, stage.value.openRoom()) }

  /** Closes the rooms that aren't of [topics]. */
  fun keep(topics: Collection<Topic>) {
    for (topic in rooms.keys - topics.toSet()) rooms.remove(topic)?.let { stage.value.closeRoom(it.id) }
  }

  /** Ends the drawing. */
  fun close() {
    closed = true
    // It waits for the picture being drawn.
    if (stage.isInitialized()) thread(name = "emotes-close") { stage.value.close() }
  }

  /** Has a frame drawn: there's something new to show, or elsewhere. */
  internal fun wake() {
    wakes.trySend(Unit)
  }

  internal suspend fun apply(room: ULong, bundle: AssetBundle): Boolean =
    withContext(reading) {
      try {
        stage.value.apply(room, bundle.encode())
      } catch (_: IllegalStateException) {
        false // Closed meanwhile.
      }
    }

  internal fun show(room: ULong, pieces: List<EmotePiece>, show: EmoteShow): EmoteLine =
    stage.value.show(clock(), room, pieces, show)

  internal fun size(view: ULong): DpSize? =
    if (closed) null else stage.value.size(view)?.let { DpSize(it.width.dp, it.height.dp) }

  /** The room each of these emotes takes up, but for those that can't be shown. */
  internal suspend fun sizes(room: ULong, names: Collection<String>): Map<String, DpSize> =
    withContext(reading) {
      buildMap {
        try {
          for (some in names.chunked(MEASURED)) {
            for ((name, size) in some.zip(stage.value.sizes(room, some))) {
              if (size != null) put(name, DpSize(size.width.dp, size.height.dp))
            }
          }
        } catch (_: IllegalStateException) {
          // Closed meanwhile.
        }
      }
    }

  internal fun hide(line: ULong) {
    if (closed) return
    stage.value.hide(line)
    wake()
  }

  /** Draws the frames as they're due. */
  internal suspend fun run() {
    while (true) {
      if (covered) snapshotFlow { covered }.first { !it }
      val next = withFrameNanos { if (stage.isInitialized()) frame().next else null }
      if (next == null) {
        wakes.receive()
      } else {
        val wait = (next - clock()) / 1_000_000
        if (wait > 0) withTimeoutOrNull(wait) { wakes.receive() }
      }
    }
  }

  private class Due(val next: Long?, val late: Boolean)

  private fun frame(): Due {
    val scale = surfaces.firstOrNull()?.density ?: 1f
    val views = surfaces.flatMap { surface -> surface.visible().map { it.view } }
    val frames = stage.value.frame(clock(), scale, views)
    for (texture in frames.textures) textures[texture.id] = texture.bitmap()
    layers = frames.frames.associate { it.view to it.layers }
    frames.freed.forEach(textures::remove)
    surfaces.forEach { it.invalidate() }
    return Due(frames.next, frames.late)
  }

  /** Waits until every emote on the screen shows as it is now. */
  internal fun settle() {
    while (stage.isInitialized() && frame().late) Thread.sleep(1)
  }

  internal fun draw(canvas: android.graphics.Canvas, view: ULong) {
    for (layer in layers[view].orEmpty()) canvas.drawLayer(layer, textures[layer.texture] ?: continue)
  }
}

internal class AppHost(private val wakes: Channel<Unit>) : EmoteHost {
  private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

  override fun wake() {
    wakes.trySend(Unit)
  }

  override fun glyph(text: String, size: Float): EmoteGlyph? {
    paint.textSize = size
    val bounds = Rect().also { paint.getTextBounds(text, 0, text.length, it) }
    if (bounds.isEmpty) return null
    val bitmap = Bitmap.createBitmap(bounds.width(), bounds.height(), Bitmap.Config.ARGB_8888)
    android.graphics.Canvas(bitmap).drawText(text, -bounds.left.toFloat(), -bounds.top.toFloat(), paint)
    val pixels = ByteArray(bitmap.byteCount)
    bitmap.copyPixelsToBuffer(ByteBuffer.wrap(pixels))
    if (!redFirst) pixels.swapRedAndBlue()
    return EmoteGlyph(
      bitmap.width.toUInt(),
      bitmap.height.toUInt(),
      pixels,
      left = bounds.left.toFloat(),
      top = -bounds.top.toFloat(),
      advance = paint.measureText(text),
    )
  }

  override fun line(size: Float): EmoteLineMetrics {
    paint.textSize = size
    return paint.fontMetrics.let { EmoteLineMetrics(-it.ascent, it.descent) }
  }
}

/**
 * Whether ARGB_8888's bytes in memory are red, green, blue and alpha, as the stage's textures are. They are on
 * Android; where its graphics run on a computer, as in tests, blue may be first.
 */
private val redFirst by lazy {
  val pixel = ByteBuffer.allocate(4)
  Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.RED) }.copyPixelsToBuffer(pixel)
  pixel[0] != 0.toByte()
}

private fun ByteArray.swapRedAndBlue() {
  for (i in indices step 4) this[i] = this[i + 2].also { this[i + 2] = this[i] }
}

/** A copy of its pixels. */
internal fun EmoteTexture.bitmap(): Bitmap {
  val memory = Pointer(address.toLong())
  val size = width.toLong() * height.toLong() * 4
  val pixels =
    if (redFirst) memory.getByteBuffer(0, size)
    else ByteBuffer.wrap(memory.getByteArray(0, size.toInt()).apply { swapRedAndBlue() })
  return Bitmap.createBitmap(width.toInt(), height.toInt(), Bitmap.Config.ARGB_8888).apply {
    copyPixelsFromBuffer(pixels)
  }
}

private val layerPaint = Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG)

internal fun android.graphics.Canvas.drawLayer(layer: EmoteLayer, bitmap: Bitmap) {
  val saved = save()
  layer.clip?.let { corners ->
    val path = Path()
    for (i in corners.indices step 2) {
      if (i == 0) path.moveTo(corners[0], corners[1]) else path.lineTo(corners[i], corners[i + 1])
    }
    path.close()
    // Smooth at its edges, as clipRect isn't.
    clipPath(path)
  }
  val matrix = android.graphics.Matrix()
  matrix.setValues(floatArrayOf(layer.a, layer.c, layer.e, layer.b, layer.d, layer.f, 0f, 0f, 1f))
  concat(matrix)
  layerPaint.alpha = (layer.opacity * 255).roundToInt()
  drawBitmap(bitmap, 0f, 0f, layerPaint)
  restoreToCount(saved)
}

/** The emotes and modifiers of a chat room, as its messages use them. */
@Stable
class EmoteRoom internal constructor(internal val emotes: Emotes, internal val id: ULong) {
  /** Changes when emotes may have come or gone, or taken up another size. */
  internal var version by mutableIntStateOf(0)
    private set

  /** The room each emote takes up. */
  internal var sizes by mutableStateOf(emptyMap<String, DpSize>())
    private set

  private val applying = Mutex()
  private var applied = RoomAssets()

  /** Takes up [assets], in place of those before. */
  suspend fun follow(assets: RoomAssets) =
    // What the stage has been given has to be known.
    withContext(NonCancellable) {
      applying.withLock {
        if (assets === applied) return@withLock
        val changes = assets.since(applied)
        applied = assets
        if (changes.emotes.isEmpty() && changes.modifiers.isEmpty() && changes.removed_ids.isEmpty()) return@withLock
        val changed = emotes.apply(id, changes)
        val gone = !changes.is_delta || changes.removed_ids.isNotEmpty()
        if (changed || changes.emotes.isNotEmpty() || gone) version++
        emotes.wake()
        sizes = emotes.sizes(id, assets.emotes.keys)
      }
    }
}

/** The emotes the app shows, if not a chat's own. */
val LocalEmotes = staticCompositionLocalOf<Emotes?> { null }

/** The room whose emotes messages show; without one they show as typed. */
val LocalEmoteRoom = staticCompositionLocalOf<EmoteRoom?> { null }

private val LocalEmoteSurface = staticCompositionLocalOf<EmoteSurface?> { null }

/** The [LocalEmotes], or this composition's own. */
@Composable
fun rememberEmotes(): Emotes {
  val given = LocalEmotes.current
  val emotes = remember(given) { given ?: Emotes() }
  DisposableEffect(emotes) { onDispose { if (given == null) emotes.close() } }
  LaunchedEffect(emotes) { emotes.run() }
  return emotes
}

/** The room of [topic], with what it has of [assets] so far. */
@Composable
fun rememberEmoteRoom(emotes: Emotes, topic: Topic, assets: RoomAssets): EmoteRoom {
  val room = remember(emotes, topic) { emotes.room(topic) }
  LaunchedEffect(room, assets) { room.follow(assets) }
  return room
}

/** A line's emotes while it's in the composition. */
@Stable
internal class ShownEmotes(private val room: EmoteRoom, pieces: List<EmotePiece>, show: EmoteShow) : RememberObserver {
  private val emotes = room.emotes
  private val line = emotes.show(room.id, pieces, show)

  /** The view of the piece at [i], if it's an emote. */
  fun view(i: Int): ULong? = line.views[i]

  /** The room a view takes up, or null if the room can't show it. */
  fun size(view: ULong): DpSize? {
    // Read, so that who asks is told when it changes.
    room.version
    return emotes.size(view)
  }

  override fun onRemembered() {}

  override fun onForgotten() = emotes.hide(line.id)

  override fun onAbandoned() = emotes.hide(line.id)
}

/** How emotes show by the user's settings. */
@Composable
internal fun emoteShow(ui: UIConfig): EmoteShow {
  // Compose keeps it up to date; 0 with the system's animations off.
  val scale = rememberCoroutineScope().coroutineContext[MotionDurationScale]?.scaleFactor ?: 1f
  return EmoteShow(ui.animate_forever, ui.emote_modifiers, ui.animate_emotes.moves(scale > 0))
}

/** Whether emotes move, given whether the [system]'s animations are on. */
internal fun UIConfig.AnimateEmotes.moves(system: Boolean) =
  when (this) {
    UIConfig.AnimateEmotes.ANIMATE_EMOTES_SYSTEM -> system
    UIConfig.AnimateEmotes.ANIMATE_EMOTES_ALWAYS -> true
    UIConfig.AnimateEmotes.ANIMATE_EMOTES_NEVER -> false
  }

/** An emote where it is on a surface. */
internal class EmoteSpot(val view: ULong) {
  var place: LayoutCoordinates? = null
  var alpha = 1f
}

/** What draws the emotes over some content, whose [EmoteView]s say where they go. */
@Stable
internal class EmoteSurface(private val emotes: Emotes) {
  var place: LayoutCoordinates? = null
  var density = 1f
  var invalidate: () -> Unit = {}
  val spots = LinkedHashSet<EmoteSpot>()

  private fun offset(spot: EmoteSpot): Offset? {
    val surface = place?.takeIf { it.isAttached } ?: return null
    val place = spot.place?.takeIf { it.isAttached } ?: return null
    return surface.localPositionOf(place, Offset.Zero)
  }

  /** The spots that may paint where the surface is in the window. */
  fun visible(): List<EmoteSpot> {
    val surface = place?.takeIf { it.isAttached } ?: return emptyList()
    val shown = surface.boundsInWindow()
    if (shown.isEmpty) return emptyList()
    val window = shown.translate(-surface.positionInWindow())
    val reach = REACH.value * density
    return spots.filter { spot ->
      val at = offset(spot) ?: return@filter false
      val (width, height) = spot.place!!.size
      at.x < window.right + reach &&
        at.x + width > window.left - reach &&
        at.y < window.bottom + reach &&
        at.y + height > window.top - reach
    }
  }

  fun draw(scope: ContentDrawScope) {
    val canvas = scope.drawContext.canvas.nativeCanvas
    val saved = canvas.save()
    canvas.clipRect(0f, 0f, scope.size.width, scope.size.height)
    // As the web has it: what comes later in the text goes over what's before it.
    val placed = spots.mapNotNull { spot -> offset(spot)?.let { it to spot } }
    for ((at, spot) in placed.sortedWith(compareBy({ it.first.y }, { it.first.x }))) {
      val before =
        if (spot.alpha < 1) {
          val reach = ceil(REACH.value * density)
          val (width, height) = spot.place!!.size
          canvas.saveLayerAlpha(
            at.x - reach,
            at.y - reach,
            at.x + width + reach,
            at.y + height + reach,
            (spot.alpha * 255).roundToInt(),
          )
        } else {
          canvas.save()
        }
      canvas.translate(at.x, at.y)
      emotes.draw(canvas, spot.view)
      canvas.restoreToCount(before)
    }
    canvas.restoreToCount(saved)
  }
}

private data class SurfaceElement(val surface: EmoteSurface) : ModifierNodeElement<SurfaceNode>() {
  override fun create() = SurfaceNode(surface)

  override fun update(node: SurfaceNode) = node.follow(surface)
}

private class SurfaceNode(private var surface: EmoteSurface) : Modifier.Node(), DrawModifierNode {
  override fun onAttach() = follow(surface)

  fun follow(next: EmoteSurface) {
    surface = next
    surface.invalidate = { if (isAttached) invalidateDraw() }
  }

  override fun ContentDrawScope.draw() {
    drawContent()
    surface.draw(this)
  }
}

/**
 * Draws the emotes of [content] over all of it, within its bounds: modifiers paint outside their emote's box, over
 * the text around it.
 */
@Composable
fun EmoteSurface(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
  val emotes = LocalEmoteRoom.current?.emotes
  if (emotes == null) return Box(modifier) { content() }
  val surface = remember(emotes) { EmoteSurface(emotes) }
  surface.density = LocalDensity.current.density
  DisposableEffect(surface) {
    emotes.surfaces += surface
    onDispose { emotes.surfaces -= surface }
  }
  Box(modifier.onGloballyPositioned { surface.place = it }.then(SurfaceElement(surface))) {
    CompositionLocalProvider(LocalEmoteSurface provides surface, content)
  }
}

/** The place of an emote, which its [EmoteSurface] draws. */
@Composable
internal fun EmoteView(view: ULong, size: DpSize, label: String, modifier: Modifier = Modifier, alpha: Float = 1f) {
  val emotes = LocalEmoteRoom.current?.emotes
  val surface = LocalEmoteSurface.current
  val spot = remember(view) { EmoteSpot(view) }
  spot.alpha = alpha
  DisposableEffect(surface, spot) {
    surface?.spots?.add(spot)
    emotes?.wake()
    onDispose {
      surface?.spots?.remove(spot)
      surface?.invalidate()
      emotes?.wake()
    }
  }
  Box(
    modifier
      .onGloballyPositioned {
        spot.place = it
        // It may have come into view.
        emotes?.wake()
        surface?.invalidate()
      }
      .size(size)
      .semantics { contentDescription = label }
  )
}

/** The emote called [name] by itself, as it comes from its room. */
@Composable
fun EmoteView(name: String, ui: UIConfig, modifier: Modifier = Modifier) {
  val room = LocalEmoteRoom.current ?: return
  val show = emoteShow(ui)
  val shown = remember(room, name, show) { ShownEmotes(room, listOf(EmotePiece.Emote(name, emptyList())), show) }
  val view = shown.view(0) ?: return
  EmoteView(view, shown.size(view) ?: return, name, modifier)
}
