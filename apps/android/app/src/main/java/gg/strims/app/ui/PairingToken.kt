// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.auth.v1.PairingToken
import gg.strims.notification.v1.Notification
import java.io.IOException
import okio.ByteString.Companion.decodeBase64

/** The pairing token in [text], as another device shows it, or null if there is none. It holds the profile's keys. */
internal fun parsePairingToken(text: String): PairingToken? {
  val bytes = text.filterNot(Char::isWhitespace).takeIf(String::isNotEmpty)?.decodeBase64() ?: return null
  return try {
    PairingToken.ADAPTER.decode(bytes).takeIf { it.auth != null && it.profile != null }
  } catch (_: IOException) {
    null
  }
}

/** Takes a pairing token, pasted or scanned. [invalid] is of the last scan. */
@Composable
internal fun PairingTokenInput(
  token: PairingToken?,
  onChange: (PairingToken?) -> Unit,
  invalid: Boolean,
  onInvalid: (Boolean) -> Unit,
) {
  val context = LocalContext.current
  val toasts = LocalToasts.current
  var pasting by remember { mutableStateOf(false) }
  var scanning by remember { mutableStateOf(false) }
  val noCamera = {
    scanning = false
    toasts.show(Phrase(R.string.landing_pairingToken_noCamera), status = Notification.Status.STATUS_ERROR)
  }
  val permission = rememberLauncherForActivityResult(RequestPermission()) { if (it) scanning = true else noCamera() }
  val hasCamera = remember { context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) }
  Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
    Text(tr(R.string.landing_pairingToken_label).uppercase(), Modifier.weight(1f))
    if (token != null || invalid) {
      val name = if (token != null) token.profile?.name.orEmpty() else tr(R.string.landing_pairingToken_invalid)
      Row(
        Modifier.clickable(onClickLabel = tr(R.string.common_remove, "name" to name), role = Role.Button) {
            onChange(null)
            onInvalid(false)
          }
          .padding(vertical = 8.dp),
        Arrangement.spacedBy(6.4.dp),
        Alignment.CenterVertically,
      ) {
        Text(name)
        if (token != null) Icon(Icons.checkFilled, Modifier.size(20.dp), Colors.pairingTokenValid)
        else Icon(Icons.alertFilled, Modifier.size(20.dp), Colors.pairingTokenInvalid)
      }
    } else {
      PrimaryButton(tr(R.string.landing_pairingToken_paste)) { pasting = true }
      if (hasCamera) {
        PrimaryButton(tr(R.string.landing_pairingToken_scan)) { permission.launch(Manifest.permission.CAMERA) }
      }
    }
  }
  if (pasting) {
    PasteDialog(onClose = { pasting = false }) {
      pasting = false
      onChange(it)
    }
  }
  if (scanning) {
    val close = { scanning = false }
    Shade(close) {
      Column(horizontalAlignment = Alignment.End) {
        CloseButton(close, 32, Colors.scannerClose)
        QrScanner(
          onScan = { text ->
            close()
            val scanned = parsePairingToken(text)
            onChange(scanned)
            onInvalid(scanned == null)
          },
          onError = noCamera,
        )
      }
    }
  }
}

@Composable
private fun Shade(onClose: () -> Unit, content: @Composable () -> Unit) =
  Dialog(onClose, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
    Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.4f)).safeDrawingPadding(), Alignment.Center) {
      content()
    }
  }

@Composable
private fun CloseButton(onClose: () -> Unit, size: Int, color: Color) =
  Icon(
    Icons.close,
    Modifier.clickable(role = Role.Button, onClick = onClose)
      .describedAs(R.string.common_close)
      .padding(8.dp)
      .size(size.dp),
    color,
  )

@Composable
internal fun PasteDialog(onClose: () -> Unit, onDone: (PairingToken) -> Unit) =
  Shade(onClose) {
    var text by remember { mutableStateOf("") }
    val token = remember(text) { parsePairingToken(text) }
    Column(
      Modifier.widthIn(max = 400.dp).fillMaxWidth().height(400.dp).shadow(8.dp).background(Colors.pairingToken),
      horizontalAlignment = Alignment.End,
    ) {
      CloseButton(onClose, 24, Colors.modalDetail)
      Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp), Arrangement.spacedBy(6.4.dp)) {
        BasicTextField(
          text,
          { text = it },
          Modifier.weight(1f).fillMaxWidth().describedAs(R.string.landing_pairingToken_label),
          textStyle = textStyle(13.3.sp, Colors.pairingTokenText).copy(fontFamily = FontFamily.Monospace),
          cursorBrush = SolidColor(Colors.pairingTokenText),
          // The keyboard is not to learn it.
          keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii),
          decorationBox = { field ->
            Box(
              Modifier.fillMaxSize()
                .clip(RoundedCornerShape(3.2.dp))
                .background(Colors.pairingTokenInput)
                .padding(8.dp)
            ) {
              if (text.isEmpty()) {
                Text(tr(R.string.landing_pairingToken_placeholder), size = 13.3.sp, color = Colors.pairingTokenPlaceholder)
              }
              field()
            }
          },
        )
        ButtonSet {
          Box(Modifier.alpha(if (token == null) 0.5f else 1f)) {
            PrimaryButton(tr(R.string.common_done)) { token?.let(onDone) }
          }
        }
      }
    }
  }
