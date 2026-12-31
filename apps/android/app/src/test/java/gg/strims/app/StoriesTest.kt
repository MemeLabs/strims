// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import android.content.Intent
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import coil3.ImageLoader
import coil3.SingletonImageLoader
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import gg.strims.app.ui.chat.Emotes
import java.util.TimeZone
import kotlin.coroutines.EmptyCoroutineContext
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.ParameterizedRobolectricTestRunner.Parameters
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Compares each story, upright and on its side, with its picture in src/test/screenshots. */
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [36])
class StoriesTest(private val story: String, private val orientation: String) {
  @get:Rule val compose = createEmptyComposeRule()

  @OptIn(ExperimentalRoborazziApi::class)
  @Test
  fun looksTheSame() {
    RuntimeEnvironment.setQualifiers((if (story.startsWith("tablet_")) tablet else phone).getValue(orientation))
    // The settings show times.
    TimeZone.setDefault(TimeZone.getTimeZone("UTC"))
    // Pictures load at once, on the thread that asks.
    SingletonImageLoader.setUnsafe {
      ImageLoader.Builder(it).coroutineContext(EmptyCoroutineContext).build()
    }
    // Stopped, the clock lets a spinner be drawn at the same angle every time.
    compose.mainClock.autoAdvance = false
    // Its own time too, and pictures that are drawn as soon as they're missing.
    val emotes = Emotes({ compose.mainClock.currentTime * 1_000_000 }, EmptyCoroutineContext, ULong.MAX_VALUE / 4u)
    StoryActivity.emotes = emotes
    val intent =
      Intent(ApplicationProvider.getApplicationContext(), StoryActivity::class.java).putExtra("story", story)
    ActivityScenario.launch<StoryActivity>(intent).use {
      compose.mainClock.advanceTimeBy(1_000)
      compose.runOnUiThread { emotes.settle() }
      captureScreenRoboImage("${story}_$orientation.png")
    }
    emotes.close()
    StoryActivity.emotes = null
  }

  companion object {
    private val phone =
      mapOf("portrait" to "w390dp-h844dp-port-mdpi", "landscape" to "w844dp-h390dp-land-mdpi")
    private val tablet =
      mapOf("portrait" to "w800dp-h1280dp-port-mdpi", "landscape" to "w1280dp-h800dp-land-mdpi")

    @JvmStatic
    @Parameters(name = "{0} {1}")
    fun parameters() = stories.keys.flatMap { story -> phone.keys.map { arrayOf(story, it) } }
  }
}
