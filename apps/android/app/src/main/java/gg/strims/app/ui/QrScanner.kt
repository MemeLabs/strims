// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.display.DisplayManager
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Size
import android.view.Surface
import android.view.TextureView
import android.widget.FrameLayout
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size as DrawSize
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleStartEffect
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

private val PICTURE = 300.dp
private const val BOX = 250f / 300
private const val SCAN_INTERVAL_MS = 100

/**
 * The rear camera's picture, whose middle square is read for a QR code until [onScan] is given one's text.
 * The camera is let go in the background. [onError] is called if there's no camera to use, or it's taken away. Needs
 * the permission to use it.
 */
@Composable
fun QrScanner(onScan: (String) -> Unit, onError: () -> Unit) {
  val scan by rememberUpdatedState(onScan)
  val fail by rememberUpdatedState(onError)
  Box(
    Modifier.size(PICTURE).clipToBounds().drawWithContent {
      drawContent()
      val side = size.width * BOX
      val box = Rect(Offset((size.width - side) / 2, (size.height - side) / 2), DrawSize(side, side))
      clipRect(box.left, box.top, box.right, box.bottom, ClipOp.Difference) {
        drawRect(Color.Black.copy(alpha = 0.48f))
        val width = 5.dp.toPx()
        val length = 40.dp.toPx()
        for (x in listOf(box.left, box.right)) for (y in listOf(box.top, box.bottom)) {
          // Of each square, what is outside the box and near its corner is left.
          val corner = Rect(Offset(x, y), length)
          val frame = box.inflate(width).intersect(corner)
          drawRect(Color.White, frame.topLeft, frame.size)
        }
      }
    }
  ) {
    val context = LocalContext.current
    val frame = remember(context) { FrameLayout(context) }
    LifecycleStartEffect(frame) {
      // A view keeps its surface in the background, and with it the camera.
      val view = TextureView(context)
      val camera = QrCamera(context, view, { scan(it) }, { fail() })
      view.surfaceTextureListener = camera
      frame.addView(view)
      // Unlike the configuration, it tells of a turn from one landscape to the other.
      val displays = context.getSystemService(DisplayManager::class.java)
      displays.registerDisplayListener(camera, null)
      onStopOrDispose {
        displays.unregisterDisplayListener(camera)
        frame.removeView(view)
      }
    }
    AndroidView({ frame }, Modifier.size(PICTURE))
  }
}

/** Shows the camera's picture in [view] while that has a surface, reading it on a thread of its own. */
private class QrCamera(
  private val context: Context,
  private val view: TextureView,
  private val onScan: (String) -> Unit,
  private val onError: () -> Unit,
) : TextureView.SurfaceTextureListener, DisplayManager.DisplayListener {
  private class Open(val thread: HandlerThread) {
    val handler = Handler(thread.looper)
    @Volatile var closed = false
    // The rest are the thread's own.
    var device: CameraDevice? = null
    var reader: ImageReader? = null
    var surface: Surface? = null
    var scanned = 0L
  }

  private var open: Open? = null
  /** The picture's size as it's seen with the device in its natural orientation. */
  private var upright: Size? = null

  override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
    try {
      start(texture)
    } catch (_: CameraAccessException) {
      onError()
    } catch (_: SecurityException) {
      onError()
    } catch (_: IllegalArgumentException) {
      // The camera was unplugged since it was listed.
      onError()
    }
  }

  override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) = turn()

  override fun onDisplayChanged(displayId: Int) = turn()

  override fun onDisplayAdded(displayId: Int) {}

  override fun onDisplayRemoved(displayId: Int) {}

  override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {}

  override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
    val open = open ?: return true
    this.open = null
    open.closed = true
    open.handler.post {
      open.device?.close()
      open.reader?.close()
      open.surface?.release()
      texture.release()
      open.thread.quitSafely()
    }
    // The camera may be writing to it until it's closed.
    return false
  }

  // The scanner is only shown with the permission.
  @SuppressLint("MissingPermission")
  private fun start(texture: SurfaceTexture) {
    val manager = context.getSystemService(CameraManager::class.java)
    val cameras = manager.cameraIdList.associateWith(manager::getCameraCharacteristics)
    val (id, camera) =
      cameras.entries.firstOrNull { it.value[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK }
        ?: cameras.entries.firstOrNull()
        ?: return onError()
    val outputs = camera[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]
    val shown = outputs?.getOutputSizes(SurfaceTexture::class.java).orEmpty().toSet()
    val size =
      outputs
        ?.getOutputSizes(ImageFormat.YUV_420_888)
        .orEmpty()
        .filter { it in shown && it.width <= 1920 && it.height <= 1080 }
        .maxByOrNull { it.width * it.height } ?: return onError()
    val onItsSide = (camera[CameraCharacteristics.SENSOR_ORIENTATION] ?: 0) % 180 != 0
    upright = if (onItsSide) Size(size.height, size.width) else size
    turn()
    texture.setDefaultBufferSize(size.width, size.height)

    val open = Open(HandlerThread("scanner").apply { start() })
    this.open = open
    manager.openCamera(id, Callback(open, texture, size), open.handler)
  }

  private fun fail(open: Open) {
    if (!open.closed) view.post { if (this.open == open) onError() }
  }

  private inner class Callback(private val open: Open, private val texture: SurfaceTexture, private val size: Size) :
    CameraDevice.StateCallback() {
    override fun onOpened(device: CameraDevice) {
      if (open.closed) return device.close()
      open.device = device
      val reader = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
      reader.setOnImageAvailableListener({ read(open, it) }, open.handler)
      open.reader = reader
      val surface = Surface(texture)
      open.surface = surface
      val session =
        object : CameraCaptureSession.StateCallback() {
          override fun onConfigured(session: CameraCaptureSession) =
            try {
              val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
              request.addTarget(surface)
              request.addTarget(reader.surface)
              request[CaptureRequest.CONTROL_AF_MODE] = CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
              session.setRepeatingRequest(request.build(), null, open.handler)
              Unit
            } catch (_: CameraAccessException) {
              fail(open)
            } catch (_: IllegalStateException) {
              // It was closed while being set up.
              fail(open)
            }

          override fun onConfigureFailed(session: CameraCaptureSession) = fail(open)
        }
      try {
        // Its replacement needs a later Android than the app does.
        @Suppress("DEPRECATION") device.createCaptureSession(listOf(surface, reader.surface), session, open.handler)
      } catch (_: CameraAccessException) {
        fail(open)
      } catch (_: IllegalStateException) {
        fail(open)
      }
    }

    override fun onDisconnected(device: CameraDevice) {
      device.close()
      fail(open)
    }

    override fun onError(device: CameraDevice, error: Int) {
      device.close()
      fail(open)
    }
  }

  private fun read(open: Open, reader: ImageReader) {
    val text =
      reader.acquireLatestImage()?.use { image ->
        val now = SystemClock.elapsedRealtime()
        if (open.closed || now - open.scanned < SCAN_INTERVAL_MS) return
        open.scanned = now
        val plane = image.planes[0]
        val luma = ByteArray(plane.rowStride * image.height)
        plane.buffer.get(luma, 0, minOf(luma.size, plane.buffer.remaining()))
        readQr(luma, plane.rowStride, image.width, image.height, (minOf(image.width, image.height) * BOX).toInt())
      } ?: return
    view.post {
      if (this.open != open) return@post
      this.open?.closed = true
      onScan(text)
    }
  }

  /** Fills the square view with the picture's middle, upright. */
  private fun turn() {
    val picture = upright ?: return
    val center = view.width / 2f
    val shorter = minOf(picture.width, picture.height).toFloat()
    val matrix = Matrix()
    // The view stretches the picture to its own shape.
    matrix.setScale(picture.width / shorter, picture.height / shorter, center, center)
    matrix.postRotate(-90f * (view.display?.rotation ?: Surface.ROTATION_0), center, center)
    view.setTransform(matrix)
  }
}

/** The text of the QR code in the middle [side] pixels square of a picture's brightness, or null if none reads. */
internal fun readQr(luma: ByteArray, stride: Int, width: Int, height: Int, side: Int): String? {
  val source =
    PlanarYUVLuminanceSource(luma, stride, height, (width - side) / 2, (height - side) / 2, side, side, false)
  return try {
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), mapOf(DecodeHintType.TRY_HARDER to true)).text
  } catch (_: ReaderException) {
    null
  }
}
