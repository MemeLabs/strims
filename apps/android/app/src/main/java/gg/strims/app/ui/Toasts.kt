// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.graphics.PixelFormat
import android.view.Gravity
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import androidx.activity.compose.LocalActivity
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCompositionContext
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.findViewTreeLifecycleOwner
import androidx.lifecycle.findViewTreeViewModelStoreOwner
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.lifecycle.setViewTreeViewModelStoreOwner
import androidx.savedstate.findViewTreeSavedStateRegistryOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.rpc.RpcException
import gg.strims.notification.v1.DismissRequest
import gg.strims.notification.v1.Event
import gg.strims.notification.v1.Notification
import gg.strims.notification.v1.NotificationFrontendClient
import java.io.IOException
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class Toast(
  val id: Long,
  val status: Notification.Status,
  val title: Phrase?,
  val message: Phrase?,
  /** It is fading out. */
  val closing: Boolean = false,
  /** The node's id for it, if it's one of the node's. */
  val notification: Long? = null,
)

/** The toasts a [ToastHost] shows: the app's own, and the node's notifications. Any thread may call it. */
class Toasts(
  private val scope: CoroutineScope,
  private val timeout: Duration = 5.seconds,
  private val closing: Duration = 500.milliseconds,
) {
  private val mutableShown = MutableStateFlow<List<Toast>>(emptyList())
  val shown: StateFlow<List<Toast>> = mutableShown

  private var nextId = 0L
  @Volatile private var node: NotificationFrontendClient? = null

  fun show(
    title: Phrase?,
    message: Phrase? = null,
    status: Notification.Status = Notification.Status.STATUS_INFO,
  ) = push(timeout) { Toast(it, status, title, message) }

  /** Shows that something the user started failed: [title] says what, [why] the reason. */
  fun error(title: Phrase, why: Throwable) =
    show(title, why.phrase(R.string.common_refused), Notification.Status.STATUS_ERROR)

  /** Takes a toast away. The node's goes once the node has dismissed it. */
  fun dismiss(toast: Toast) {
    if (toast.notification == null) return mutableShown.update { all -> all.filter { it.id != toast.id } }
    val node = node ?: return
    scope.launch {
      try {
        node.dismiss(DismissRequest(listOf(toast.notification)))
      } catch (_: IOException) {} catch (_: TimeoutCancellationException) {}
    }
  }

  /** Shows the node's notifications, until cancelled. */
  suspend fun follow(node: NotificationFrontendClient) {
    this.node = node
    try {
      node.watch().collect { res -> res.event?.let { onEvent(it, System.currentTimeMillis()) } }
    } catch (_: RpcException) {
      // The node doesn't serve them.
    } finally {
      this.node = null
      mutableShown.update { all -> all.filter { it.notification == null } }
    }
  }

  /** A watch starts with every notification the node keeps, those long shown among them. */
  internal fun onEvent(event: Event, now: Long) {
    event.Dismiss?.let { id -> mutableShown.update { all -> all.filter { it.notification != id } } }
    val n = event.notification ?: return
    val left = timeout - (now - n.created_at).coerceAtLeast(0).milliseconds
    if (left <= Duration.ZERO) return
    push(left) { Toast(it, n.status, n.title.quoted(), n.message.quoted(), notification = n.id) }
  }

  private fun String.quoted() = takeIf(String::isNotBlank)?.let(Phrase::Quote)

  private fun push(time: Duration, toast: (Long) -> Toast) {
    val id = synchronized(this) { nextId++ }
    mutableShown.update { it + toast(id) }
    scope.launch {
      delay(time)
      mutableShown.update { all -> all.map { if (it.id == id) it.copy(closing = true) else it } }
      delay(closing)
      mutableShown.update { all -> all.filter { it.id != id } }
    }
  }
}

/** The toasts of the [ToastHost] around it; without one, they show nowhere. */
val LocalToasts = staticCompositionLocalOf { Toasts(CoroutineScope(Dispatchers.Default)) }

/** Shows [toasts] over [content] and its dialogs. */
@Composable
fun ToastHost(toasts: Toasts, content: @Composable () -> Unit) {
  CompositionLocalProvider(LocalToasts provides toasts, content = content)
  val shown by toasts.shown.collectAsState()
  if (shown.isEmpty()) return
  val seen = remember { mutableSetOf<Long>() }
  // The newest window is on top. A dialog takes the focus as it opens, so the toasts' is made again over it.
  key(LocalWindowInfo.current.isWindowFocused) {
    ToastWindow {
      Column(Modifier.padding(5.dp), Arrangement.spacedBy(5.dp)) {
        for (toast in shown) key(toast.id) { ToastItem(toast, seen) { toasts.dismiss(toast) } }
      }
    }
  }
}

/** A window in the screen's top right corner, which takes touches in its bounds alone, and never the focus. */
@Composable
private fun ToastWindow(content: @Composable () -> Unit) {
  val activity = LocalActivity.current ?: return
  val parent = rememberCompositionContext()
  val current by rememberUpdatedState(content)
  DisposableEffect(activity) {
    val decor = activity.window.decorView
    val view =
      ComposeView(activity).apply {
        setViewTreeLifecycleOwner(decor.findViewTreeLifecycleOwner())
        setViewTreeViewModelStoreOwner(decor.findViewTreeViewModelStoreOwner())
        setViewTreeSavedStateRegistryOwner(decor.findViewTreeSavedStateRegistryOwner())
        setParentCompositionContext(parent)
        setContent { current() }
      }
    val params =
      LayoutParams(
        LayoutParams.WRAP_CONTENT,
        LayoutParams.WRAP_CONTENT,
        LayoutParams.TYPE_APPLICATION,
        LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_HARDWARE_ACCELERATED,
        PixelFormat.TRANSLUCENT,
      )
    @Suppress("RtlHardcoded")
    params.gravity = Gravity.TOP or Gravity.RIGHT
    val shown =
      try {
        activity.windowManager.addView(view, params)
        true
      } catch (_: WindowManager.BadTokenException) {
        // The activity is going.
        false
      }
    onDispose {
      view.disposeComposition()
      if (shown) activity.windowManager.removeViewImmediate(view)
    }
  }
}

/** A node may send megabytes. */
private const val MAX_TEXT = 500

private val easeOut = CubicBezierEasing(0f, 0f, 0.58f, 1f)

@Composable
private fun ToastItem(toast: Toast, seen: MutableSet<Long>, onDismiss: () -> Unit) {
  var open by remember { mutableStateOf(toast.id in seen) }
  val title = toast.title?.let { tr(it).take(MAX_TEXT) }
  val message = toast.message?.let { tr(it).take(MAX_TEXT) }
  val view = LocalView.current
  LaunchedEffect(Unit) {
    // A live region that is new isn't read out.
    @Suppress("DEPRECATION")
    if (seen.add(toast.id)) view.announceForAccessibility(listOfNotNull(title, message).joinToString("\n"))
    open = true
  }
  val opacity by animateFloatAsState(if (open && !toast.closing) 1f else 0f, tween(500, easing = easeOut))
  Row(
    Modifier.width(300.dp)
      .alpha(opacity)
      .background(Colors.notification)
      .border(1.dp, Color.Black)
      .semantics(mergeDescendants = true) {}
      .clickable(null, null, onClickLabel = tr(R.string.chat_dismiss), onClick = onDismiss)
      .padding(11.dp),
    Arrangement.spacedBy(5.dp),
    Alignment.CenterVertically,
  ) {
    val icon =
      when (toast.status) {
        Notification.Status.STATUS_INFO -> Icons.alertCircle
        Notification.Status.STATUS_SUCCESS -> Icons.checkCircle
        Notification.Status.STATUS_WARNING -> Icons.alert
        Notification.Status.STATUS_ERROR -> Icons.alertOctagon
      }
    Icon(icon, Modifier.size(16.dp))
    val both = title != null && message != null
    title?.let { Text(it, if (both) Modifier.weight(1f, fill = false) else Modifier) }
    message?.let { Text(it, if (both) Modifier.weight(2f, fill = false) else Modifier) }
  }
}
