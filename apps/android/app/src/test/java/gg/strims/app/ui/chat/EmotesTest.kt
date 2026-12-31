// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.chat

import android.graphics.Bitmap
import android.graphics.Color
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.assertWidthIsEqualTo
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performFirstLinkClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import gg.strims.app.chat.ChatConfig
import gg.strims.app.chat.ChatMessage
import gg.strims.app.chat.ChatThread
import gg.strims.app.chat.RoomAssets
import gg.strims.app.chat.Topic
import gg.strims.ppspp.proto.AssetBundle
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteEffect
import gg.strims.ppspp.proto.EmoteEffect.SpriteAnimation
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.Message
import gg.strims.ppspp.proto.Message.Entities
import gg.strims.ppspp.proto.Message.Entities.Bounds
import gg.strims.ppspp.proto.Modifier as EmoteModifier
import gg.strims.ppspp.proto.StyleSheet
import gg.strims.ppspp.proto.UIConfig.AnimateEmotes
import java.io.ByteArrayOutputStream
import kotlin.coroutines.EmptyCoroutineContext
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

private const val SIDE = 30

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "mdpi")
class EmotesTest {
  /** The system's scale of its animations' durations. */
  private val system =
    object : MotionDurationScale {
      override var scaleFactor by mutableFloatStateOf(1f)
    }

  @get:Rule val compose = createComposeRule(system)

  private var now = 0L
  private val emotes = Emotes({ now }, EmptyCoroutineContext, ULong.MAX_VALUE / 4u)

  @After fun close() = emotes.close()

  private fun emote(id: Long, name: String, color: Int): Emote {
    val png = ByteArrayOutputStream()
    Bitmap.createBitmap(SIDE, SIDE, Bitmap.Config.ARGB_8888)
      .apply { eraseColor(color) }
      .compress(Bitmap.CompressFormat.PNG, 100, png)
    val data = png.toByteArray().toByteString()
    val image = EmoteImage(data, EmoteFileType.FILE_TYPE_PNG, SIDE, SIDE, EmoteScale.EMOTE_SCALE_1X)
    return Emote(id = id, name = name, images = listOf(image))
  }

  /** Shows its colors in turn, each for half a second. */
  private fun sprite(id: Long, name: String, vararg colors: Int): Emote {
    val png = ByteArrayOutputStream()
    Bitmap.createBitmap(SIDE * colors.size, SIDE, Bitmap.Config.ARGB_8888)
      .apply { colors.forEachIndexed { i, it -> for (x in 0 until SIDE) for (y in 0 until SIDE) setPixel(i * SIDE + x, y, it) } }
      .compress(Bitmap.CompressFormat.PNG, 100, png)
    val data = png.toByteArray().toByteString()
    val image =
      EmoteImage(data, EmoteFileType.FILE_TYPE_PNG, SIDE, SIDE * colors.size, EmoteScale.EMOTE_SCALE_1X)
    val frames = SpriteAnimation(colors.size, colors.size * 500, iteration_count = 1, loop_forever = true)
    return Emote(id = id, name = name, images = listOf(image), effects = listOf(EmoteEffect(sprite_animation = frames)))
  }

  private var assets by mutableStateOf(RoomAssets())
  private var message by mutableStateOf<Message?>(null)
  private var config by mutableStateOf(ChatConfig())
  private var dimmed by mutableStateOf(false)

  private val topic = Topic(Topic.Type.Room, "a".encodeUtf8())
  private val actions = MessageActions({}, {}, {})
  private var shift by mutableStateOf(0.dp)

  private fun inRoom(content: @Composable () -> Unit) =
    compose.setContent {
      CompositionLocalProvider(LocalEmotes provides emotes) {
        val emotes = rememberEmotes()
        CompositionLocalProvider(LocalEmoteRoom provides rememberEmoteRoom(emotes, topic, assets), content)
      }
    }

  private fun show(first: Message) {
    message = first
    inRoom {
      Box(Modifier.size(300.dp).clipToBounds()) {
        EmoteSurface(Modifier.size(300.dp).offset { IntOffset(shift.roundToPx(), 0) }) {
          message?.let { ChatMessageView(ChatMessage(1, it), false, true, config, null, dimmed, actions) }
        }
      }
    }
  }

  private fun list(messages: List<Message>) = inRoom {
    val thread =
      ChatThread(topic, "n".encodeUtf8(), messages = messages.mapIndexed { i, it -> ChatMessage(i.toLong(), it) })
    Messages(thread, config, null, actions, {}, {}, Modifier.size(300.dp))
  }

  private fun message(vararg emotes: Entities.Emote, spoiler: Entities.Spoiler? = null) =
    Message(body = "a b c d e", nick = "n", entities = Entities(emotes = emotes.toList(), spoilers = listOfNotNull(spoiler)))

  /** How many px of the screen are the color, once all of it is drawn. */
  private fun count(color: Int): Int {
    compose.waitForIdle()
    compose.runOnUiThread { emotes.settle() }
    return shown(color)
  }

  /** How many are as the app has drawn it by itself. */
  private fun shown(color: Int): Int {
    val shot = compose.onRoot().captureToImage().asAndroidBitmap()
    val pixels = IntArray(shot.width * shot.height)
    shot.getPixels(pixels, 0, shot.width, 0, 0, shot.width, shot.height)
    return pixels.count { it == color }
  }

  @Test
  fun anEmoteShowsOnceItsRoomHasIt() {
    show(message(Entities.Emote(Bounds(2, 3), "red")))
    assertEquals(0, count(Color.RED))
    compose.onNodeWithText("a b c d e", substring = true).assertExists()
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED)))
    assertEquals(SIDE * SIDE, count(Color.RED))
    // With its margins.
    compose.onNodeWithContentDescription("red").assertWidthIsEqualTo((SIDE + 6).dp)
    assets += AssetBundle(is_delta = true, removed_ids = listOf(1))
    assertEquals(0, count(Color.RED))
    compose.onNodeWithText("a b c d e", substring = true).assertExists()
  }

  @Test
  fun aModifierPaintsOutsideItsEmotesBox() {
    val css = ".this { transform: scale(2); }"
    assets +=
      AssetBundle(
        emotes = listOf(emote(1, "red", Color.RED)),
        modifiers = listOf(EmoteModifier(id = 2, name = "big", style_sheet = StyleSheet(css = css))),
      )
    show(message(Entities.Emote(Bounds(4, 5), "red", listOf("big"))))
    compose.onNodeWithContentDescription("red:big").assertExists()
    val painted = count(Color.RED)
    assert(painted > SIDE * SIDE) { painted }
  }

  @Test
  fun aSpoilersEmotesAreKeptFromView() {
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED), emote(2, "blue", Color.BLUE)))
    val both = arrayOf(Entities.Emote(Bounds(2, 3), "red"), Entities.Emote(Bounds(6, 7), "blue"))
    show(message(*both, spoiler = Entities.Spoiler(Bounds(4, 9))))
    assertEquals(SIDE * SIDE, count(Color.RED))
    assertEquals(0, count(Color.BLUE))
  }

  @Test
  fun anEmoteDimsWithItsMessageAndGoesWithIt() {
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED)))
    show(message(Entities.Emote(Bounds(2, 3), "red")))
    assertEquals(SIDE * SIDE, count(Color.RED))
    dimmed = true
    assertEquals(0, count(Color.RED))
    dimmed = false
    assertEquals(SIDE * SIDE, count(Color.RED))
    message = null
    assertEquals(0, count(Color.RED))
  }

  @Test
  fun aCompactEmoteDoesntStretchItsLine() {
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED)))
    show(message(Entities.Emote(Bounds(2, 3), "red")))
    fun height() = compose.onNodeWithText("a ", substring = true).fetchSemanticsNode().size.height
    assertEquals(SIDE * SIDE, count(Color.RED))
    val stretched = height()
    config = config.copy(ui = config.ui.copy(compact_emote_spacing = true))
    // Its top may be past that of the surface.
    val painted = count(Color.RED)
    assert(painted >= SIDE * SIDE * 3 / 4) { painted }
    assert(height() < stretched) { "${height()} of $stretched" }
    compose.onNodeWithContentDescription("red").assertWidthIsEqualTo((SIDE + 6).dp)
  }

  @Test
  fun emotesMoveAsTheSettingOrTheSystemSays() {
    assets += AssetBundle(emotes = listOf(sprite(1, "both", Color.RED, Color.BLUE)))
    show(message(Entities.Emote(Bounds(2, 3), "both")))
    fun moves(setting: AnimateEmotes, scale: Float): Boolean {
      config = config.copy(ui = config.ui.copy(animate_emotes = setting))
      system.scaleFactor = scale
      assertEquals(SIDE * SIDE, count(Color.RED) + count(Color.BLUE))
      // It starts anew as it changes, if it moves.
      val seen = List(4) { count(Color.BLUE).also { now += 500_000_000 } > 0 }
      return seen.distinct().size == 2
    }
    assertEquals(true, moves(AnimateEmotes.ANIMATE_EMOTES_SYSTEM, 1f))
    assertEquals(false, moves(AnimateEmotes.ANIMATE_EMOTES_SYSTEM, 0f))
    assertEquals(true, moves(AnimateEmotes.ANIMATE_EMOTES_SYSTEM, 0.5f))
    assertEquals(true, moves(AnimateEmotes.ANIMATE_EMOTES_ALWAYS, 0f))
    assertEquals(false, moves(AnimateEmotes.ANIMATE_EMOTES_NEVER, 1f))
  }

  @Test
  fun aSpoilerClosedAgainHidesItsEmoteAtOnce() {
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED)))
    list(listOf(message(Entities.Emote(Bounds(6, 7), "red"), spoiler = Entities.Spoiler(Bounds(4, 9)))))
    compose.waitForIdle()
    assertEquals(0, shown(Color.RED))
    fun toggle() =
      compose.onNode(hasText("a b", substring = true)).performFirstLinkClick {
        (it.item as? LinkAnnotation.Clickable)?.tag == "spoiler"
      }
    toggle()
    compose.waitUntil(5_000) { shown(Color.RED) == SIDE * SIDE }
    toggle()
    compose.waitForIdle()
    assertEquals(0, shown(Color.RED))
  }

  @Test
  fun emotesFollowTheirMessagesAsTheyScroll() {
    assets += AssetBundle(emotes = listOf(emote(1, "red", Color.RED), emote(2, "blue", Color.BLUE)))
    // The newest is blue, and the oldest.
    list(List(40) { message(Entities.Emote(Bounds(2, 3), if (it % 39 == 0) "blue" else "red")) })
    val whole = SIDE * SIDE
    compose.waitUntil(5_000) { shown(Color.BLUE) == whole && shown(Color.RED) > whole }
    val list = compose.onNode(hasScrollToIndexAction())
    list.performScrollToIndex(20)
    compose.waitUntil(5_000) { shown(Color.BLUE) == 0 && shown(Color.RED) > whole }
    list.performScrollToIndex(39)
    compose.waitUntil(5_000) { shown(Color.BLUE) == whole }
    list.performScrollToIndex(0)
    compose.waitUntil(5_000) { shown(Color.BLUE) == whole && shown(Color.RED) > whole }
  }

  @Test
  fun onlyEmotesInViewAreDrawn() {
    assets += AssetBundle(emotes = listOf(sprite(1, "both", Color.RED, Color.BLUE)))
    show(message(Entities.Emote(Bounds(2, 3), "both")))
    compose.waitUntil(5_000) { shown(Color.RED) == SIDE * SIDE }
    fun drawn() = compose.runOnIdle { emotes.surfaces.sumOf { it.visible().size } }
    assertEquals(1, drawn())
    shift = 300.dp
    assertEquals(0, drawn())
    shift = 0.dp
    assertEquals(1, drawn())
    compose.waitUntil(5_000) { shown(Color.RED) == SIDE * SIDE }

    // Something over them stops them, and they go on from there without it.
    emotes.covered = true
    compose.waitForIdle()
    now += 600_000_000
    compose.mainClock.advanceTimeBy(2_000)
    assertEquals(SIDE * SIDE, shown(Color.RED))
    emotes.covered = false
    compose.waitUntil(5_000) { shown(Color.BLUE) == SIDE * SIDE }
  }

  @Test
  fun aRoomKnowsTheSizesOfItsEmotes() {
    assets += AssetBundle(emotes = List(40) { emote(it + 1L, "e$it", Color.RED) })
    show(message())
    fun sizes() = compose.runOnIdle { emotes.room(topic).sizes }
    assertEquals(40, sizes().size)
    assertEquals((SIDE + 6).dp, sizes()["e39"]?.width)
    assets += AssetBundle(is_delta = true, removed_ids = listOf(40))
    assertEquals(null, sizes()["e39"])
    assertEquals(39, sizes().size)
  }

  @Test
  fun aServersOddEmotesAreHarmless() {
    fun odd(id: Long, name: String) =
      Emote(
        id = id,
        name = name,
        images =
          listOf(EmoteImage("?".encodeUtf8(), EmoteFileType.FILE_TYPE_PNG, 1 shl 30, -1, EmoteScale.EMOTE_SCALE_1X)),
      )
    assets += AssetBundle(emotes = listOf(odd(1, ""), odd(2, "Big"), emote(3, "red", Color.RED)))
    show(message(Entities.Emote(Bounds(0, 1), ""), Entities.Emote(Bounds(2, 3), "Big"), Entities.Emote(Bounds(4, 5), "red")))
    assertEquals(SIDE * SIDE, count(Color.RED))
  }
}
