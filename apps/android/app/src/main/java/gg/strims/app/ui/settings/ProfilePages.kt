// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.graphics.Bitmap
import android.graphics.Color.BLACK
import android.graphics.Color.WHITE
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.WriterException
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.ui.InputError
import gg.strims.app.ui.LocalToasts
import gg.strims.app.ui.Text
import gg.strims.app.ui.textStyle
import gg.strims.app.ui.tr
import gg.strims.profile.v1.DeleteDeviceRequest
import gg.strims.profile.v1.Device

@Composable
internal fun ProfilePage(settings: Settings) =
  PageColumn(tr(R.string.settings_profile_heading), null) {
    Group {
      ForwardLink(tr(R.string.settings_profile_pairingToken)) { settings.open(Page.PairingToken) }
      ForwardLink(tr(R.string.settings_profile_devices)) { settings.open(Page.Devices) }
    }
  }

@Composable
internal fun DevicesPage(settings: Settings) {
  val task = remember { Task(settings.scope) }
  var current by remember { mutableStateOf<Device?>(null) }
  val devices = loaded {
    val res = settings.frontend.profile.listDevices()
    current = res.current_device
    listOfNotNull(res.current_device) + res.devices
  }
  val wide = LocalWide.current
  val medium = with(LocalDensity.current) { LocalWindowInfo.current.containerSize.width.toDp() } >= 576.dp
  TablePage(
    tr(R.string.settings_profile_heading),
    settings.back(Page.Devices),
    devices,
    task,
    listOfNotNull(
      TableColumn(R.string.settings_form_id, 1.4f).takeIf { wide },
      TableColumn(R.string.settings_profile_os, 0.6f),
      TableColumn(R.string.settings_profile_device).takeIf { medium },
      TableColumn(R.string.settings_profile_lastLogin),
    ),
    id = { it.id },
    menu = { device ->
      if (device == current) emptyList()
      else
        listOf(
          MenuItem(R.string.common_delete) {
            task.run(Phrase(R.string.settings_profile_deleteDeviceError)) {
              settings.frontend.profile.deleteDevice(DeleteDeviceRequest(device.id))
              devices.reload()
            }
          }
        )
    },
  ) {
    listOfNotNull("${it.id.toULong()}".takeIf { wide }, it.os, it.device.takeIf { medium }, formatTime(it.last_login))
  }
}

@Composable
internal fun PairingTokenPage(settings: Settings) {
  val context = LocalContext.current
  val toasts = LocalToasts.current
  val token = loaded { settings.frontend.replication.createPairingToken().token.required().encodeByteString().base64() }
  PageColumn(tr(R.string.settings_profile_heading), settings.back(Page.PairingToken)) {
    Group {
      token.error?.let { InputError(it) }
      token.value?.let { code ->
        LabelRow(tr(R.string.settings_profile_token)) {
          val image = remember(code) { qrCode(code)?.asImageBitmap() }
          if (image == null) {
            Text(tr(R.string.settings_profile_tokenTooLong), Modifier.padding(vertical = 8.dp))
          } else {
            Image(
              image,
              tr(R.string.settings_profile_tokenQRCode),
              Modifier.widthIn(max = 500.dp).fillMaxWidth().aspectRatio(1f),
              filterQuality = FilterQuality.None,
            )
          }
          BasicText(
            code,
            Modifier.clickable(role = Role.Button, onClickLabel = tr(R.string.settings_profile_copyToken)) {
                copySecret(context, toasts, code, R.string.settings_profile_tokenCopied)
              }
              .padding(10.dp),
            textStyle(13.sp).copy(fontFamily = FontFamily.Monospace, lineBreak = LineBreak.Simple),
          )
        }
      }
    }
  }
}

/** [text] as a QR code, a pixel a module, or null if none holds it. */
private fun qrCode(text: String): Bitmap? {
  val hints = mapOf(EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.L)
  val code =
    try {
      QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, hints)
    } catch (_: WriterException) {
      return null
    }
  val pixels = IntArray(code.width * code.height) { if (code[it % code.width, it / code.width]) BLACK else WHITE }
  return Bitmap.createBitmap(pixels, code.width, code.height, Bitmap.Config.ARGB_8888)
}

@Composable
internal fun AppearancePage(chatOnLeft: ChatOnLeft) =
  PageColumn(tr(R.string.settings_appearance_heading), null) {
    Group {
      ToggleRow(
        tr(R.string.settings_appearance_chatOnLeft),
        chatOnLeft.value,
        chatOnLeft.onChange,
        tr(R.string.settings_appearance_chatOnLeftDescription),
      )
    }
  }
