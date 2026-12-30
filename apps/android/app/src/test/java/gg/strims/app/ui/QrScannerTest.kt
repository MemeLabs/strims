// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.Manifest
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.util.Size
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.lifecycle.Lifecycle
import kotlin.math.roundToInt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowCameraCharacteristics
import org.robolectric.shadows.StreamConfigurationMapBuilder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class QrScannerTest {
  @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

  private var errors = 0

  /** The camera's thread, which lives as long as the camera is held. */
  private fun held() = Thread.getAllStackTraces().keys.any { it.name == "scanner" }

  private fun view(root: View = compose.activity.window.decorView): TextureView? =
    root as? TextureView
      ?: (root as? ViewGroup)?.let { group -> (0 until group.childCount).firstNotNullOfOrNull { view(group.getChildAt(it)) } }

  private fun addCamera() {
    shadowOf(compose.activity.application).grantPermissions(Manifest.permission.CAMERA)
    val camera = ShadowCameraCharacteristics.newCameraCharacteristics()
    val size = Size(1280, 720)
    val sizes =
      StreamConfigurationMapBuilder.newBuilder().addOutputSize(size).addOutputSize(ImageFormat.YUV_420_888, size).build()
    shadowOf(camera).run {
      set(CameraCharacteristics.LENS_FACING, CameraCharacteristics.LENS_FACING_BACK)
      set(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP, sizes)
    }
    shadowOf(compose.activity.getSystemService(CameraManager::class.java)).addCamera("0", camera)
  }

  /** Gives the picture its surface, which only a drawn view gets. */
  private fun draw() = compose.runOnUiThread {
    val view = view()!!
    val texture = SurfaceTexture(0)
    view.setSurfaceTexture(texture)
    view.surfaceTextureListener!!.onSurfaceTextureAvailable(texture, 300, 300)
  }

  @Test
  fun `the camera is held only while the scanner is in front`() {
    addCamera()
    val open = mutableStateOf(true)
    compose.setContent { if (open.value) QrScanner({}, { errors++ }) }
    compose.waitForIdle()
    draw()
    assertEquals(true, held())
    compose.activityRule.scenario.moveToState(Lifecycle.State.CREATED)
    compose.waitUntil(5_000) { !held() }
    compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
    compose.waitForIdle()
    draw()
    assertEquals(true, held())
    open.value = false
    compose.waitForIdle()
    compose.waitUntil(5_000) { !held() }
    assertNull(view())
    assertEquals(0, errors)
  }

  @Test
  fun `the picture turns with the screen, from one landscape to the other too`() {
    addCamera()
    val open = mutableStateOf(true)
    compose.setContent { if (open.value) QrScanner({}, { errors++ }) }
    compose.waitForIdle()
    draw()
    fun corner() = FloatArray(2).also { view()!!.getTransform(null).mapVectors(it, floatArrayOf(0f, 1f)) }.map { it.roundToInt() }
    val display = shadowOf(compose.activity.windowManager.defaultDisplay)
    display.setRotation(Surface.ROTATION_90)
    compose.waitForIdle()
    val left = corner()
    display.setRotation(Surface.ROTATION_270)
    compose.waitForIdle()
    assertEquals(left.map { -it }, corner())
    assertEquals(true, left.any { it != 0 })
    open.value = false
    compose.waitForIdle()
    compose.waitUntil(5_000) { !held() }
  }

  @Test
  fun `a device without a camera fails once`() {
    compose.setContent { QrScanner({}, { errors++ }) }
    compose.waitForIdle()
    draw()
    assertEquals(1, errors)
    assertEquals(false, held())
  }
}
