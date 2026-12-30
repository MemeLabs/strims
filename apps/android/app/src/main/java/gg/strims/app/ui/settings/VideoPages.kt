// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.settings.isAddressLength
import gg.strims.app.settings.isHostOptionalPort
import gg.strims.app.settings.isHostPort
import gg.strims.app.settings.isHttpUrl
import gg.strims.app.ui.InputError
import gg.strims.app.ui.LocalToasts
import gg.strims.app.ui.readIcon
import gg.strims.app.ui.tr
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
  PageColumn(tr(R.string.settings_videoIngress_heading), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enabled = remember { form.field(saved.enabled) }
      val server = remember {
        form.field(saved.server_addr) {
          when {
            it.isBlank() -> Phrase(R.string.settings_videoIngress_serverRequired)
            !isAddressLength(it) -> Phrase(R.string.settings_videoIngress_serverTooLong)
            !isHostPort(it) -> Phrase(R.string.settings_videoIngress_serverInvalid)
            else -> null
          }
        }
      }
      val public = remember {
        form.field(saved.public_server_addr) {
          when {
            !isAddressLength(it) -> Phrase(R.string.settings_videoIngress_publicTooLong)
            it.isNotEmpty() && !isHostOptionalPort(it) -> Phrase(R.string.settings_videoIngress_publicInvalid)
            else -> null
          }
        }
      }
      FormGroup(form) {
        ToggleRow(tr(R.string.settings_form_enable), enabled)
        TextRow(
          tr(R.string.settings_videoIngress_server),
          server,
          tr(R.string.settings_videoIngress_serverPlaceholder),
          required = true,
          tr(R.string.settings_videoIngress_serverDescription),
          KeyboardType.Uri,
        )
        TextRow(
          tr(R.string.settings_videoIngress_public),
          public,
          tr(R.string.settings_videoIngress_publicPlaceholder),
          description = tr(R.string.settings_videoIngress_publicDescription),
          keyboard = KeyboardType.Uri,
        )
        Buttons {
          Button(tr(R.string.settings_form_save), form.dirty && !form.busy) {
            form.save {
              val next =
                saved.copy(enabled = enabled.value, server_addr = server.value, public_server_addr = public.value)
              api.setConfig(VideoIngressSetConfigRequest(next))
            }
          }
        }
        ForwardLink(tr(R.string.settings_videoChannel_heading)) { settings.open(Page.VideoChannels) }
      }
    }
  }
}

@Composable
internal fun VideoEgressPage(settings: Settings) {
  val api = settings.frontend.hlsEgress
  val config = loaded { api.getConfig().config.required() }
  PageColumn(tr(R.string.settings_videoEgress_heading), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enabled = remember { form.field(saved.enabled) }
      val public = remember {
        form.field(saved.public_server_addr) {
          when {
            !isAddressLength(it) -> Phrase(R.string.settings_videoEgress_publicTooLong)
            it.isNotEmpty() && !isHttpUrl(it) -> Phrase(R.string.settings_videoEgress_publicInvalid)
            else -> null
          }
        }
      }
      FormGroup(form) {
        ToggleRow(tr(R.string.settings_form_enable), enabled)
        TextRow(
          tr(R.string.settings_videoEgress_public),
          public,
          tr(R.string.settings_videoEgress_publicPlaceholder),
          description = tr(R.string.settings_videoEgress_publicDescription),
          keyboard = KeyboardType.Uri,
        )
        Buttons {
          Button(tr(R.string.settings_form_save), form.dirty && !form.busy) {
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
  val visit = LocalVisit.current
  val api = settings.frontend.videoChannels
  val context = LocalContext.current
  val toasts = LocalToasts.current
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
    tr(R.string.settings_videoChannel_heading),
    settings.back(Page.VideoChannels),
    channels,
    task,
    listOf(TableColumn(R.string.settings_form_title), TableColumn(R.string.settings_form_url)),
    id = { it.id },
    menu = { channel ->
      listOf(
        MenuItem(R.string.settings_videoChannel_copyKey) {
          task.run(Phrase(R.string.settings_videoChannel_keyError)) {
            copySecret(context, toasts, getUrl(channel.id).stream_key, R.string.settings_videoChannel_keyCopied)
          }
        },
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_videoChannel_deleteError)) {
            api.delete(VideoChannelDeleteRequest(channel.id))
            channels.reload()
          }
        },
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_videoChannel_create) { settings.open(Page.NewVideoChannel(empty = false)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewVideoChannel(empty = true)) },
    onOpen = { settings.open(Page.EditVideoChannel(it.id)) },
  ) {
    listOf(it.directory_listing_snippet?.title.orEmpty(), urls[it.id].orEmpty())
  }
}

@Composable
internal fun NewVideoChannelPage(settings: Settings, page: Page.NewVideoChannel) =
  PageColumn(tr(R.string.settings_videoChannel_create), settings.back(page)) {
    VideoChannelForm(settings, page, VideoChannel(), tr(R.string.settings_videoChannel_create)) { snippet, key ->
      settings.frontend.videoChannels.create(VideoChannelCreateRequest(snippet, key), IMAGE_TIMEOUT)
    }
  }

@Composable
internal fun EditVideoChannelPage(settings: Settings, page: Page.EditVideoChannel) {
  val api = settings.frontend.videoChannels
  val channel = loaded { api.get(VideoChannelGetRequest(page.id)).channel.required() }
  PageColumn(tr(R.string.settings_videoChannel_edit), settings.back(page)) {
    channel.error?.let { InputError(it) }
    channel.value?.let { saved ->
      VideoChannelForm(settings, page, saved, tr(R.string.settings_videoChannel_update)) { snippet, key ->
        api.update(VideoChannelUpdateRequest(page.id, snippet, key), IMAGE_TIMEOUT)
      }
    }
  }
}

@Composable
private fun themeColors(): List<Pair<Int, String>> =
  listOf(
    0x000000 to tr(R.string.common_color_black),
    0xff0000 to tr(R.string.common_color_red),
    0x00ff00 to tr(R.string.common_color_green),
    0x0000ff to tr(R.string.common_color_blue),
  )

/** A snippet's picture encodes to at most 32 KiB, its fields included. */
private const val MAX_LOGO_BYTES = 32 * 1024L - 64

private fun atMost(length: Int, @StringRes message: Int): (String) -> Phrase? = {
  if (it.length > length) Phrase(message) else null
}

@Composable
private fun VideoChannelForm(
  settings: Settings,
  page: Page,
  saved: VideoChannel,
  action: String,
  save: suspend (ListingSnippet, ByteString) -> Unit,
) {
  val visit = LocalVisit.current
  val snippet = saved.directory_listing_snippet ?: ListingSnippet()
  val form = remember { Form(settings.scope) }
  val name = remember {
    form.field(snippet.channel_name) {
      required(R.string.settings_videoChannel_nameRequired)(it)
        ?: atMost(100, R.string.settings_videoChannel_nameTooLong)(it)
    }
  }
  val logo = remember { form.field(snippet.channel_logo?.image, picture(R.string.settings_videoChannel_logoRequired)) }
  val title = remember {
    form.field(snippet.title) {
      required(R.string.settings_form_titleRequired)(it) ?: atMost(100, R.string.settings_form_titleTooLong)(it)
    }
  }
  val description = remember {
    form.field(snippet.description, atMost(500, R.string.settings_videoChannel_descriptionTooLong))
  }
  val color = remember { form.field(snippet.theme_color) }
  val tags = remember { form.tags(snippet.tags) }
  val network = remember { form.field(saved.local?.network_key?.takeIf { it.size > 0 }, networkRequired) }
  FormGroup(form) {
    TextRow(tr(R.string.settings_videoChannel_name), name, tr(R.string.settings_videoChannel_name), required = true)
    ImageRow(tr(R.string.settings_videoChannel_logo), logo) { context, uri -> readIcon(context, uri, MAX_LOGO_BYTES) }
    TextRow(tr(R.string.settings_form_title), title, tr(R.string.settings_form_title), required = true, prose = true)
    TextRow(
      tr(R.string.settings_videoChannel_description),
      description,
      tr(R.string.settings_videoChannel_description),
      minLines = 2,
      prose = true,
    )
    SelectRow(
      tr(R.string.settings_videoChannel_themeColor),
      color,
      themeColors(),
      tr(R.string.settings_videoChannel_customColor),
    )
    TagsRow(tr(R.string.settings_videoChannel_tags), tags)
    NetworkRow(settings, tr(R.string.settings_form_network), network)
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
          settings.leave(visit, Page.VideoChannels)
        }
      }
    }
  }
}
