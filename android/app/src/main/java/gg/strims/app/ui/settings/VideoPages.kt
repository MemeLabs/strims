// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import gg.strims.app.rpc.required
import gg.strims.app.settings.isAddressLength
import gg.strims.app.settings.isHostOptionalPort
import gg.strims.app.settings.isHostPort
import gg.strims.app.settings.isHttpUrl
import gg.strims.app.ui.InputError
import gg.strims.app.ui.readIcon
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.ListingSnippetImage
import gg.strims.video.v1.HLSEgressSetConfigRequest
import gg.strims.video.v1.VideoChannel
import gg.strims.video.v1.VideoChannelCreateRequest
import gg.strims.video.v1.VideoChannelDeleteRequest
import gg.strims.video.v1.VideoChannelGetRequest
import gg.strims.video.v1.VideoChannelUpdateRequest
import gg.strims.video.v1.VideoIngressGetChannelURLRequest
import gg.strims.video.v1.VideoIngressGetChannelURLResponse
import gg.strims.video.v1.VideoIngressSetConfigRequest
import java.io.IOException
import kotlinx.coroutines.TimeoutCancellationException
import okio.ByteString

@Composable
internal fun VideoIngressPage(settings: Settings) {
  val api = settings.frontend.videoIngress
  val config = loaded { api.getConfig().config.required() }
  PageColumn("Video Ingress", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enabled = remember { form.field(saved.enabled) }
      val server = remember {
        form.field(saved.server_addr) {
          when {
            it.isBlank() -> "Server address is required"
            !isAddressLength(it) -> "Server address is too long"
            !isHostPort(it) -> "Server address must be host:port, e.g. 127.0.0.1:1935"
            else -> null
          }
        }
      }
      val public = remember {
        form.field(saved.public_server_addr) {
          when {
            !isAddressLength(it) -> "Public address is too long"
            it.isNotEmpty() && !isHostOptionalPort(it) ->
              "Public address must be a host, optionally with a port, e.g. ingress.strims.gg"
            else -> null
          }
        }
      }
      FormGroup(form) {
        ToggleRow("Enable", enabled)
        TextRow(
          "Server address",
          server,
          "eg. 127.0.0.1:1935",
          required = true,
          "RTMP server address",
          KeyboardType.Uri,
        )
        TextRow(
          "Public address",
          public,
          "ex: ingress.strims.gg",
          description = "Public address where broadcasters can reach the RTMP server.",
          keyboard = KeyboardType.Uri,
        )
        Buttons {
          Button("Save Changes", form.dirty && !form.busy) {
            form.save {
              val next =
                saved.copy(enabled = enabled.value, server_addr = server.value, public_server_addr = public.value)
              api.setConfig(VideoIngressSetConfigRequest(next))
            }
          }
        }
        ForwardLink("Channels") { settings.open(Page.VideoChannels) }
      }
    }
  }
}

@Composable
internal fun VideoEgressPage(settings: Settings) {
  val api = settings.frontend.hlsEgress
  val config = loaded { api.getConfig().config.required() }
  PageColumn("Video Egress", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enabled = remember { form.field(saved.enabled) }
      val public = remember {
        form.field(saved.public_server_addr) {
          when {
            !isAddressLength(it) -> "Public address is too long"
            it.isNotEmpty() && !isHttpUrl(it) ->
              "Public address must be an http:// or https:// URL, e.g. https://cdn.strims.gg"
            else -> null
          }
        }
      }
      FormGroup(form) {
        ToggleRow("Enable", enabled)
        TextRow(
          "Public address",
          public,
          "ex: https://cdn.strims.gg",
          description = "Public address where clients can reach the HLS server.",
          keyboard = KeyboardType.Uri,
        )
        Buttons {
          Button("Save Changes", form.dirty && !form.busy) {
            form.save {
              api.setConfig(HLSEgressSetConfigRequest(saved.copy(enabled = enabled.value, public_server_addr = public.value)))
            }
          }
        }
      }
    }
  }
}

@Composable
internal fun VideoChannelsPage(settings: Settings) {
  val api = settings.frontend.videoChannels
  val context = LocalContext.current
  val task = remember { Task(settings.scope) }
  val getUrl: suspend (Long) -> VideoIngressGetChannelURLResponse = {
    settings.frontend.videoIngress.getChannelURL(VideoIngressGetChannelURLRequest(it))
  }
  var urls by remember { mutableStateOf(emptyMap<Long, String>()) }
  val channels = loaded { api.list(timeout = IMAGE_TIMEOUT).channels }
  LaunchedEffect(channels.value) {
    for (channel in channels.value.orEmpty()) {
      try {
        urls += channel.id to getUrl(channel.id).url
      } catch (_: IOException) {} catch (_: TimeoutCancellationException) {}
    }
  }
  TablePage(
    "Channels",
    settings.back(Page.VideoChannels),
    channels,
    task,
    listOf(TableColumn("Title"), TableColumn("URL")),
    id = { it.id },
    menu = { channel ->
      listOf(
        MenuItem("Copy Stream Key") {
          task.run("Error getting the stream key") {
            copySecret(context, getUrl(channel.id).stream_key, "Stream key copied to clipboard")
          }
        },
        MenuItem("Delete") {
          task.run("Error deleting the channel") {
            api.delete(VideoChannelDeleteRequest(channel.id))
            channels.reload()
          }
        },
      )
    },
    controls = {
      TitleMenu("Create", MenuItem("Create channel") { settings.open(Page.NewVideoChannel(empty = false)) })
    },
    onEmpty = { settings.leave(Page.VideoChannels, Page.NewVideoChannel(empty = true)) },
    onOpen = { settings.open(Page.EditVideoChannel(it.id)) },
  ) {
    listOf(it.directory_listing_snippet?.title.orEmpty(), urls[it.id].orEmpty())
  }
}

@Composable
internal fun NewVideoChannelPage(settings: Settings, page: Page.NewVideoChannel) =
  PageColumn("Create Channel", settings.back(page)) {
    VideoChannelForm(settings, page, VideoChannel(), "Create Channel") { snippet, key ->
      settings.frontend.videoChannels.create(VideoChannelCreateRequest(snippet, key), IMAGE_TIMEOUT)
    }
  }

@Composable
internal fun EditVideoChannelPage(settings: Settings, page: Page.EditVideoChannel) {
  val api = settings.frontend.videoChannels
  val channel = loaded { api.get(VideoChannelGetRequest(page.id)).channel.required() }
  PageColumn("Edit Channel", settings.back(page)) {
    channel.error?.let { InputError(it) }
    channel.value?.let { saved ->
      VideoChannelForm(settings, page, saved, "Update Channel") { snippet, key ->
        api.update(VideoChannelUpdateRequest(page.id, snippet, key), IMAGE_TIMEOUT)
      }
    }
  }
}

private val themeColors = listOf(0x000000 to "black", 0xff0000 to "red", 0x00ff00 to "green", 0x0000ff to "blue")

/** A snippet's picture encodes to at most 32 KiB, its fields included. */
private const val MAX_LOGO_BYTES = 32 * 1024L - 64

private fun atMost(length: Int, message: String): (String) -> String? = { if (it.length > length) message else null }

@Composable
private fun VideoChannelForm(
  settings: Settings,
  page: Page,
  saved: VideoChannel,
  action: String,
  save: suspend (ListingSnippet, ByteString) -> Unit,
) {
  val snippet = saved.directory_listing_snippet ?: ListingSnippet()
  val form = remember { Form(settings.scope) }
  val name = remember {
    form.field(snippet.channel_name) {
      required("Channel name is required")(it) ?: atMost(100, "Channel name too long")(it)
    }
  }
  val logo = remember { form.field(snippet.channel_logo?.image, picture("Channel logo is required")) }
  val title = remember {
    form.field(snippet.title) { required("Title is required")(it) ?: atMost(100, "Title too long")(it) }
  }
  val description = remember { form.field(snippet.description, atMost(500, "Description too long")) }
  val color = remember { form.field(snippet.theme_color) }
  val tags = remember { form.field(snippet.tags) }
  val network = remember { form.field(saved.local?.network_key?.takeIf { it.size > 0 }, networkRequired) }
  FormGroup(form) {
    TextRow("Channel name", name, "Channel name", required = true)
    ImageRow("Channel logo", logo) { context, uri -> readIcon(context, uri, MAX_LOGO_BYTES) }
    TextRow("Title", title, "Title", required = true)
    TextRow("Description", description, "Description", minLines = 2)
    SelectRow("Theme Color", color, themeColors, "Custom")
    TagsRow("Tags", tags)
    NetworkRow(settings, "Network", network)
    Buttons {
      Button(action, form.dirty && !form.busy) {
        form.submit {
          val next =
            snippet.copy(
              channel_name = name.value,
              channel_logo = ListingSnippetImage(image = logo.value),
              title = title.value,
              description = description.value,
              theme_color = color.value,
              tags = tags.value,
            )
          save(next, network.value.required())
          settings.leave(page, Page.VideoChannels)
        }
      }
    }
  }
}
