// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.Html
import android.view.View
import android.view.ViewGroup
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleStartEffect
import gg.strims.app.BuildConfig
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.session.label
import gg.strims.app.session.playerUrl
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import okhttp3.HttpUrl

val EMBED_BAR_HEIGHT = 40.dp

/** The view a service's player shows full screen, over the whole window, while it does. */
@Stable
class EmbedFullscreen {
  var showing by mutableStateOf(false)
    private set
  private var view: View? = null
  private var callback: WebChromeClient.CustomViewCallback? = null

  /** Shows [view] over [window] at once: until it's attached the page is hidden, and players pause. */
  fun show(view: View, window: ViewGroup, callback: WebChromeClient.CustomViewCallback) {
    hide()
    view.setBackgroundColor(android.graphics.Color.BLACK)
    window.addView(view, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    this.view = view
    this.callback = callback
    showing = true
  }

  /** Has the page leave full screen; it then asks for its view to be taken down, by [hide]. */
  fun exit() {
    callback?.onCustomViewHidden()
  }

  fun hide() {
    view?.let { (it.parent as? ViewGroup)?.removeView(it) }
    view = null
    callback = null
    showing = false
  }
}

/**
 * Whether the app shows the player full screen, not the player itself. Twitch's won't play while something covers its
 * page, as its own full screen does.
 */
val Embed.expands: Boolean
  get() =
    service == Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_STREAM ||
      service == Service.DIRECTORY_LISTING_EMBED_SERVICE_TWITCH_VOD

/**
 * A stream in its service's own player, over a bar of the app's controls: nothing may cover the player.
 * [expanded], it's alone.
 */
@Composable
fun EmbedPlayer(
  embed: Embed,
  fullscreen: EmbedFullscreen,
  expanded: Boolean,
  onExpand: () -> Unit,
  onClose: () -> Unit,
  modifier: Modifier = Modifier,
) =
  Column(modifier.background(Color.Black)) {
    key(embed) { ServicePlayer(embed, fullscreen, Modifier.fillMaxWidth().weight(1f)) }
    if (!expanded) {
      Row(
        Modifier.fillMaxWidth().height(EMBED_BAR_HEIGHT).background(Colors.layoutPlayer).padding(start = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Text(tr(embed.label), Modifier.weight(1f), 14.4.sp, maxLines = 1)
        if (embed.expands) BarButton(Icons.fullscreen, tr(R.string.player_fullScreen), onExpand)
        BarButton(Icons.close, tr(R.string.player_close), onClose)
      }
    }
  }

@Composable
private fun BarButton(icon: ImageVector, label: String, onClick: () -> Unit) =
  Icon(
    icon,
    Modifier.semantics { contentDescription = label }
      .clickable(role = Role.Button, onClick = onClick)
      .padding(8.dp)
      .size(24.dp),
  )

@Composable
private fun ServicePlayer(embed: Embed, fullscreen: EmbedFullscreen, modifier: Modifier) {
  var failure by remember { mutableStateOf<Phrase?>(null) }
  var webView by remember { mutableStateOf<WebView?>(null) }
  LifecycleStartEffect(webView) {
    webView?.onResume()
    onStopOrDispose { webView?.onPause() }
  }
  val url = remember(embed) { embed.playerUrl(EmbedPage.HOST) }
  val why = failure
  Box(modifier) {
    when {
      url == null -> Unplayable(Phrase(R.string.player_unknownService))
      why != null -> Unplayable(why, onRetry = { failure = null })
      else ->
        AndroidView(
          { context -> createWebView(context, embed, url, fullscreen) { failure = it }.also { webView = it } },
          Modifier.fillMaxSize(),
          onRelease = {
            fullscreen.hide()
            it.destroy()
          },
        )
    }
  }
}

@SuppressLint("SetJavaScriptEnabled")
private fun createWebView(
  context: Context,
  embed: Embed,
  url: HttpUrl,
  fullscreen: EmbedFullscreen,
  onFail: (Phrase) -> Unit,
): WebView =
  WebView(context).apply {
    layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    setBackgroundColor(android.graphics.Color.BLACK)
    settings.javaScriptEnabled = true
    settings.domStorageEnabled = true
    settings.mediaPlaybackRequiresUserGesture = false
    settings.allowFileAccess = false
    settings.allowContentAccess = false
    webChromeClient =
      object : WebChromeClient() {
        override fun onShowCustomView(view: View, callback: CustomViewCallback) =
          fullscreen.show(view, rootView as ViewGroup, callback)

        override fun onHideCustomView() = fullscreen.hide()
      }
    webViewClient =
      object : WebViewClient() {
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest) =
          EmbedPage.serve(request.url, url, !embed.expands)

        // The player's document, and not what it loads in turn.
        private fun isPlayer(request: Uri) = request.toString() == url.toString()

        // The page stays on the player; links out of it are the browser's.
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
          if (!request.isForMainFrame) return false
          if (request.hasGesture() && request.url.scheme == "https") {
            try {
              context.startActivity(Intent(Intent.ACTION_VIEW, request.url))
            } catch (_: ActivityNotFoundException) {}
          }
          return true
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
          if (isPlayer(request.url)) onFail(describe(error.errorCode, url.host))
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, res: WebResourceResponse) {
          if (isPlayer(request.url))
            onFail(Phrase(R.string.player_hostError, "host" to url.host, "status" to "${res.statusCode}"))
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
          onFail(Phrase(R.string.player_stopped))
          return true
        }
      }
    loadUrl(EmbedPage.URL)
  }

private fun describe(error: Int, host: String): Phrase =
  when (error) {
    WebViewClient.ERROR_HOST_LOOKUP,
    WebViewClient.ERROR_CONNECT,
    WebViewClient.ERROR_IO -> Phrase(R.string.player_hostUnreachable, "host" to host)
    WebViewClient.ERROR_TIMEOUT -> Phrase(R.string.player_hostTimeout, "host" to host)
    WebViewClient.ERROR_FAILED_SSL_HANDSHAKE -> Phrase(R.string.player_hostInsecure, "host" to host)
    else -> Phrase(R.string.player_hostFailed, "host" to host)
  }

/** The page the players are framed in: a stub the app serves itself, until one is hosted. */
private object EmbedPage {
  // YouTube has apps identify themselves by their id.
  const val HOST = BuildConfig.APPLICATION_ID
  const val URL = "https://$HOST/embed"

  /** Answers the page's own host, which is never asked for over the network. */
  fun serve(request: Uri, player: HttpUrl, fullscreen: Boolean): WebResourceResponse? {
    if (request.host != HOST) return null
    val found = request.path == "/embed"
    val body = if (found) html(player, fullscreen) else ""
    return WebResourceResponse(
      "text/html",
      "utf-8",
      if (found) 200 else 404,
      if (found) "OK" else "Not Found",
      mapOf("Referrer-Policy" to "strict-origin-when-cross-origin"),
      body.byteInputStream(),
    )
  }

  private fun html(player: HttpUrl, fullscreen: Boolean) =
    """
    <!doctype html>
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <style>
      html, body { margin: 0; height: 100%; background: #000; overflow: hidden }
      iframe { display: block; width: 100%; height: 100%; border: 0 }
    </style>
    <iframe
      src="${Html.escapeHtml(player.toString())}"
      allow="autoplay; encrypted-media${if (fullscreen) "; fullscreen" else ""}"></iframe>
    """
      .trimIndent()
}
