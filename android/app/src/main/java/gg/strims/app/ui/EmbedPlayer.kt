// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleStartEffect
import gg.strims.app.BuildConfig
import gg.strims.app.session.label
import gg.strims.app.session.playerUrl
import gg.strims.network.v1.directory.Listing.Embed

val EMBED_BAR_HEIGHT = 40.dp

/** The view a service's player shows full screen, while it does. */
@Stable
class EmbedFullscreen {
  var view by mutableStateOf<View?>(null)
    private set
  private var callback: WebChromeClient.CustomViewCallback? = null

  fun show(view: View, callback: WebChromeClient.CustomViewCallback) {
    this.view = view
    this.callback = callback
  }

  /** Has the page leave full screen; it then asks for its view to be taken down, by [hide]. */
  fun exit() {
    callback?.onCustomViewHidden()
  }

  fun hide() {
    view = null
    callback = null
  }
}

/** A stream in its service's own player, over a bar to close it: nothing may cover the player. */
@Composable
fun EmbedPlayer(embed: Embed, fullscreen: EmbedFullscreen, onClose: () -> Unit, modifier: Modifier = Modifier) =
  Column(modifier.background(Color.Black)) {
    key(embed) { ServicePlayer(embed, fullscreen, Modifier.fillMaxWidth().weight(1f)) }
    Row(
      Modifier.fillMaxWidth().height(EMBED_BAR_HEIGHT).background(Colors.layoutPlayer).padding(start = 10.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      Text(embed.label, Modifier.weight(1f), 14.4.sp, maxLines = 1)
      Icon(
        Icons.close,
        Modifier.semantics { contentDescription = "Close" }
          .clickable(role = Role.Button, onClick = onClose)
          .padding(8.dp)
          .size(24.dp),
      )
    }
  }

@Composable
private fun ServicePlayer(embed: Embed, fullscreen: EmbedFullscreen, modifier: Modifier) {
  var failure by remember { mutableStateOf<String?>(null) }
  var webView by remember { mutableStateOf<WebView?>(null) }
  LifecycleStartEffect(webView) {
    webView?.onResume()
    onStopOrDispose { webView?.onPause() }
  }
  val url = remember(embed) { embed.playerUrl(EmbedPage.HOST)?.toString() }
  Box(modifier) {
    when {
      url == null -> Unplayable("The app doesn't know this service.")
      failure != null -> Unplayable(failure.orEmpty())
      else ->
        AndroidView(
          { context -> createWebView(context, url, fullscreen) { failure = it }.also { webView = it } },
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
  url: String,
  fullscreen: EmbedFullscreen,
  onFail: (String) -> Unit,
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
        override fun onShowCustomView(view: View, callback: CustomViewCallback) = fullscreen.show(view, callback)

        override fun onHideCustomView() = fullscreen.hide()
      }
    webViewClient =
      object : WebViewClient() {
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest) =
          EmbedPage.serve(request.url, url)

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
          if (request.url.toString() == url) onFail(error.description.toString())
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, res: WebResourceResponse) {
          if (request.url.toString() == url) onFail("The service answered ${res.statusCode}.")
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
          onFail("The player stopped.")
          return true
        }
      }
    loadUrl(EmbedPage.URL)
  }

/** The page the players are framed in: a stub the app serves itself, until one is hosted. */
private object EmbedPage {
  // YouTube has apps identify themselves by their id.
  const val HOST = BuildConfig.APPLICATION_ID
  const val URL = "https://$HOST/embed"

  /** Answers the page's own host, which is never asked for over the network. */
  fun serve(request: Uri, player: String): WebResourceResponse? {
    if (request.host != HOST) return null
    val found = request.path == "/embed"
    val body = if (found) html(player) else ""
    return WebResourceResponse(
      "text/html",
      "utf-8",
      if (found) 200 else 404,
      if (found) "OK" else "Not Found",
      mapOf("Referrer-Policy" to "strict-origin-when-cross-origin"),
      body.byteInputStream(),
    )
  }

  private fun html(player: String) =
    """
    <!doctype html>
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <style>
      html, body { margin: 0; height: 100%; background: #000; overflow: hidden }
      iframe { display: block; width: 100%; height: 100%; border: 0 }
    </style>
    <iframe src="${android.text.Html.escapeHtml(player)}" allow="autoplay; fullscreen; encrypted-media"></iframe>
    """
      .trimIndent()
}
