// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.phrase
import gg.strims.app.rpc.required
import gg.strims.app.ui.Colors
import gg.strims.app.ui.Icon
import gg.strims.app.ui.Icons
import gg.strims.app.ui.InputError
import gg.strims.app.ui.Text
import gg.strims.app.ui.TextBox
import gg.strims.app.ui.describedAs
import gg.strims.app.ui.readEmote
import gg.strims.app.ui.tr
import gg.strims.ppspp.proto.CreateEmoteRequest
import gg.strims.ppspp.proto.DeleteEmoteRequest
import gg.strims.ppspp.proto.Emote
import gg.strims.ppspp.proto.EmoteContributor
import gg.strims.ppspp.proto.EmoteEffect
import gg.strims.ppspp.proto.EmoteFileType
import gg.strims.ppspp.proto.EmoteImage
import gg.strims.ppspp.proto.EmoteScale
import gg.strims.ppspp.proto.GetEmoteRequest
import gg.strims.ppspp.proto.ListEmoteLabelsRequest
import gg.strims.ppspp.proto.ListEmotesRequest
import gg.strims.ppspp.proto.ListModifiersRequest
import gg.strims.ppspp.proto.UpdateEmoteRequest
import gg.strims.ppspp.proto.UpdateEmotesRequest
import gg.strims.type.Image
import gg.strims.type.ImageType
import java.io.IOException
import kotlinx.coroutines.launch

@Composable
internal fun EmotesPage(settings: Settings, page: Page.Emotes) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val task = remember { Task(settings.scope) }
  val emotes = loaded {
    api.listEmotes(ListEmotesRequest(page.server, listOf(ListEmotesRequest.Part.PART_META)), IMAGE_TIMEOUT).emotes
  }
  var query by remember { mutableStateOf("") }
  var picked by remember { mutableStateOf(emptySet<Long>()) }
  val find = { all: List<Emote> ->
    all.filter { e -> (e.labels + e.name).any { it.contains(query.trim(), ignoreCase = true) } }
  }
  val search = { text: String ->
    query = text
    // Only what's shown is acted on.
    picked = picked intersect find(emotes.value.orEmpty()).map { it.id }.toSet()
  }
  val enable = { value: Boolean ->
    task.run(Phrase(if (value) R.string.settings_emotes_enableError else R.string.settings_emotes_disableError)) {
      api.updateEmotes(UpdateEmotesRequest(page.server, picked.toList(), enable = value))
      emotes.reload()
    }
  }
  val wide = LocalWide.current
  TablePage(
    tr(R.string.settings_emotes_heading),
    settings.back(page),
    emotes,
    task,
    if (wide) listOf(TableColumn(R.string.settings_form_title), TableColumn(R.string.settings_form_labels))
    else listOf(TableColumn(R.string.settings_form_title)),
    id = { it.id },
    menu = { emote ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_emotes_deleteError)) {
            api.deleteEmote(DeleteEmoteRequest(page.server, emote.id))
            picked -= emote.id
            emotes.reload()
          }
        }
      )
    },
    controls = {
      SearchBox(tr(R.string.settings_emotes_search), query, search, Modifier.weight(1f, fill = false))
      TitleMenu(
        null,
        MenuItem(R.string.settings_emotes_enableSelected) { if (picked.isNotEmpty()) enable(true) },
        MenuItem(R.string.settings_emotes_disableSelected) { if (picked.isNotEmpty()) enable(false) },
        MenuItem(R.string.settings_emotes_create, divided = true) {
          settings.open(Page.NewEmote(page.server, empty = false))
        },
        MenuItem(R.string.settings_emotes_createSeveral) { settings.open(Page.NewEmotes(page.server)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewEmote(page.server, empty = true)) },
    shown = find,
    lead = { emote ->
      if (emote == null) {
        val ids = find(emotes.value.orEmpty()).map { it.id }.toSet()
        val all = ids.isNotEmpty() && picked.containsAll(ids)
        Checkbox(tr(R.string.common_selectAll), all) { picked = if (it) picked + ids else picked - ids }
        Box(Modifier.width(14.dp))
      } else {
        Checkbox(tr(R.string.common_select, "name" to emote.name), emote.id in picked) {
          picked = if (it) picked + emote.id else picked - emote.id
        }
        Box(Modifier.width(14.dp)) {
          if (emote.enable)
            Box(
              Modifier.describedAs(R.string.settings_emotes_enabled).size(6.dp).background(Colors.toggleOn, CircleShape)
            )
        }
      }
    },
    onOpen = { settings.open(Page.EditEmote(page.server, it.id)) },
    labels = if (wide) Emote::labels else null,
  ) { emote ->
    listOf(emote.name)
  }
}

@Composable
private fun Checkbox(label: String, checked: Boolean, onChange: (Boolean) -> Unit) =
  Box(
    Modifier.size(44.dp, 40.dp)
      .semantics { contentDescription = label }
      .toggleable(checked, role = Role.Checkbox, onValueChange = onChange),
    Alignment.Center,
  ) {
    val shape = RoundedCornerShape(3.dp)
    Box(
      Modifier.size(18.dp)
        .background(if (checked) Colors.toggleOn else Colors.input, shape)
        .border(1.dp, Colors.inputTextDisabled, shape),
      Alignment.Center,
    ) {
      if (checked) Icon(Icons.check, Modifier.size(14.dp))
    }
  }

@Composable
internal fun NewEmotePage(settings: Settings, page: Page.NewEmote) =
  PageColumn(tr(R.string.settings_emotes_create), settings.back(page)) {
    EmoteForm(settings, page, page.server, Emote(), tr(R.string.settings_emotes_create)) {
      settings.frontend.chatServers.createEmote(
        CreateEmoteRequest(
          server_id = page.server,
          name = it.name,
          images = it.images,
          effects = it.effects,
          contributor = it.contributor,
          labels = it.labels,
          enable = it.enable,
        ),
        IMAGE_TIMEOUT,
      )
    }
  }

@Composable
internal fun EditEmotePage(settings: Settings, page: Page.EditEmote) {
  val api = settings.frontend.chatServers
  val emote = loaded { api.getEmote(GetEmoteRequest(page.id), IMAGE_TIMEOUT).emote.required() }
  PageColumn(tr(R.string.settings_emotes_edit), settings.back(page)) {
    emote.error?.let { InputError(it) }
    emote.value?.let { saved ->
      EmoteForm(settings, page, page.server, saved, tr(R.string.settings_emotes_update)) {
        api.updateEmote(
          UpdateEmoteRequest(
            server_id = page.server,
            id = page.id,
            name = it.name,
            images = it.images,
            effects = it.effects,
            contributor = it.contributor,
            labels = it.labels,
            enable = it.enable,
          ),
          IMAGE_TIMEOUT,
        )
      }
    }
  }
}

private val scales =
  listOf(
    EmoteScale.EMOTE_SCALE_1X to "1x",
    EmoteScale.EMOTE_SCALE_2X to "2x",
    EmoteScale.EMOTE_SCALE_4X to "4x",
  )

@Composable
private fun EmoteForm(
  settings: Settings,
  page: Page,
  server: Long,
  saved: Emote,
  action: String,
  save: suspend (Emote) -> Unit,
) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val modifiers = loaded { api.listModifiers(ListModifiersRequest(server), IMAGE_TIMEOUT).modifiers.map { it.name } }
  val labelOptions = loaded { api.listEmoteLabels(ListEmoteLabelsRequest(server)).Labels }

  val savedImage = saved.images.firstOrNull()
  val css = saved.effects.firstNotNullOfOrNull { it.custom_css }
  val sprite = saved.effects.firstNotNullOfOrNull { it.sprite_animation }

  val form = remember { Form(settings.scope) }
  val count = { n: Int? -> form.field("${n?.toUInt() ?: 0}", wholeNumber(0L..UInt.MAX_VALUE.toLong())) }
  val name = remember { form.field(saved.name, required(R.string.common_nameRequired)) }
  val image = remember { form.field(savedImage?.toImage(), picture()) }
  val scale = remember { form.field(savedImage?.scale ?: EmoteScale.EMOTE_SCALE_1X) }
  val contributor = remember { form.field(saved.contributor?.name.orEmpty()) }
  val contributorLink = remember { form.field(saved.contributor?.link.orEmpty()) }
  val wrappers = remember { form.field("${css?.extra_wrap_count ?: 0}", wrapperCount) }
  val wrapAdjacent = remember { form.field(css?.wrap_adjacent ?: false) }
  val animated = remember { form.field(sprite != null) }
  val frames = remember { count(sprite?.frame_count) }
  val duration = remember { count(sprite?.duration_ms) }
  val loops = remember { count(sprite?.iteration_count) }
  val endFrame = remember { count(sprite?.end_on_frame) }
  val forever = remember { form.field(sprite?.loop_forever ?: false) }
  val alternate = remember { form.field(sprite?.alternate_direction ?: false) }
  val defaults = remember {
    form.tags(saved.effects.firstNotNullOfOrNull { it.default_modifiers }?.modifiers.orEmpty())
  }
  val labels = remember { form.tags(saved.labels) }
  val enable = remember { form.field(saved.enable) }
  val sheet = remember { StyleSheetFields(form, css?.style_sheet) }

  val effects = {
    listOfNotNull(
      if (!animated.value) null
      else
        EmoteEffect(
          sprite_animation =
            EmoteEffect.SpriteAnimation(
              frame_count = frames.number,
              duration_ms = duration.number,
              iteration_count = loops.number,
              end_on_frame = endFrame.number,
              loop_forever = forever.value,
              alternate_direction = alternate.value,
            )
        ),
      if (sheet.value == null && wrappers.number == 0 && !wrapAdjacent.value) null
      else EmoteEffect(custom_css = EmoteEffect.CustomCSS(sheet.value, wrappers.number, wrapAdjacent.value)),
      if (defaults.value.isEmpty()) null
      else EmoteEffect(default_modifiers = EmoteEffect.DefaultModifiers(defaults.value)),
    )
  }

  FormGroup(form) {
    TextRow(tr(R.string.settings_form_name), name, tr(R.string.settings_emotes_namePlaceholder), required = true)
    ImageRow(tr(R.string.settings_form_image), image, ::readEmote)
    SelectRow(tr(R.string.settings_emotes_scale), scale, scales, searchable = false)
    TextRow(tr(R.string.settings_emotes_contributor), contributor)
    TextRow(tr(R.string.settings_emotes_contributorLink), contributorLink, keyboard = KeyboardType.Uri)
    NumberRow(
      tr(R.string.settings_chatStyle_extraWrappers),
      wrappers,
      tr(R.string.settings_chatStyle_extraWrappersPlaceholder),
    )
    ToggleRow(tr(R.string.settings_emotes_wrapAdjacent), wrapAdjacent)
    StyleSheetRows(sheet)
    ToggleRow(tr(R.string.settings_emotes_animated), animated)
    NumberRow(tr(R.string.settings_emotes_frameCount), frames, enabled = animated.value)
    NumberRow(tr(R.string.settings_emotes_duration), duration, enabled = animated.value)
    NumberRow(tr(R.string.settings_emotes_loops), loops, enabled = animated.value)
    NumberRow(tr(R.string.settings_emotes_endOnFrame), endFrame, enabled = animated.value)
    ToggleRow(tr(R.string.settings_emotes_loopForever), forever, enabled = animated.value)
    ToggleRow(tr(R.string.settings_emotes_alternate), alternate, enabled = animated.value)
    TagsRow(tr(R.string.settings_emotes_defaultModifiers), defaults, modifiers.value.orEmpty(), modifiers.loading)
    TagsRow(tr(R.string.settings_form_labels), labels, labelOptions.value.orEmpty(), labelOptions.loading)
    ToggleRow(tr(R.string.settings_form_enable), enable)
    Buttons {
      Button(action, !form.busy) {
        form.submit {
          save(
            Emote(
                name = name.value,
                images =
                  listOf(image.value.required().toEmoteImage(scale.value)) +
                    // The same picture at other scales, unless it's another now.
                    if (image.dirty) emptyList() else saved.images.drop(1),
                effects = effects(),
                contributor =
                  if (contributor.value.isBlank()) null else EmoteContributor(contributor.value, contributorLink.value),
                labels = labels.value,
                enable = enable.value,
              )
              .fitting()
          )
          settings.leave(visit, Page.Emotes(server))
        }
      }
    }
  }
}

private fun EmoteImage.toImage(): Image {
  val type =
    when (file_type) {
      EmoteFileType.FILE_TYPE_PNG -> ImageType.IMAGE_TYPE_PNG
      EmoteFileType.FILE_TYPE_GIF -> ImageType.IMAGE_TYPE_GIF
      else -> ImageType.IMAGE_TYPE_UNDEFINED
    }
  return Image(type, height, width, data_)
}

private fun Image.toEmoteImage(scale: EmoteScale): EmoteImage {
  val fileType =
    when (type) {
      ImageType.IMAGE_TYPE_PNG -> EmoteFileType.FILE_TYPE_PNG
      ImageType.IMAGE_TYPE_GIF -> EmoteFileType.FILE_TYPE_GIF
      else -> EmoteFileType.FILE_TYPE_UNDEFINED
    }
  return EmoteImage(data_, fileType, height, width, scale)
}

private class StagedEmote(form: Form, name: String, image: Image) {
  val name = form.field(name, required(R.string.settings_emotes_nameRequired))
  val image = form.field<Image?>(image, picture())
}

/** Emotes from several pictures at once. Those created leave the page, so a retry makes only the rest. */
@Composable
internal fun NewEmotesPage(settings: Settings, page: Page.NewEmotes) {
  val visit = LocalVisit.current
  val api = settings.frontend.chatServers
  val context = LocalContext.current
  val scope = rememberCoroutineScope()
  val form = remember { Form(settings.scope) }
  val labels = remember { form.tags() }
  val labelOptions = loaded { api.listEmoteLabels(ListEmoteLabelsRequest(page.server)).Labels }
  val staged = remember { mutableStateListOf<StagedEmote>() }
  var refused by remember { mutableStateOf<Phrase?>(null) }
  val drop = { emote: StagedEmote ->
    staged.remove(emote)
    form.remove(emote.name)
    form.remove(emote.image)
  }
  // The photo picker would give numbers for the files' names.
  val picker =
    rememberLauncherForActivityResult(OpenMultipleDocuments()) { uris ->
      scope.launch {
        refused = null
        for (uri in uris) {
          try {
            staged += StagedEmote(form, fileName(context, uri), readEmote(context, uri))
          } catch (e: IOException) {
            refused = e.phrase(R.string.common_imageUnreadable)
          }
        }
      }
    }
  PageColumn(tr(R.string.settings_emotes_createAll), settings.back(page)) {
    FormGroup(form) {
      TagsRow(tr(R.string.settings_form_labels), labels, labelOptions.value.orEmpty(), labelOptions.loading)
      LabelRow(tr(R.string.settings_emotes_images), error = refused) {
        Column(
          Modifier.size(128.dp).describedAs(R.string.settings_emotes_addImages).clickable(role = Role.Button) {
            picker.launch(arrayOf("image/*"))
          },
          Arrangement.Center,
          Alignment.CenterHorizontally,
        ) {
          Icon(Icons.addPhoto, Modifier.size(30.dp))
          Text(tr(R.string.common_upload).uppercase(), size = 12.8.sp, color = Colors.inputText)
        }
      }
      for (emote in staged) {
        key(emote) {
          TextRow(
            tr(R.string.settings_form_name),
            emote.name,
            tr(R.string.settings_emotes_namePlaceholder),
            required = true,
          )
          ImageRow(tr(R.string.settings_form_image), emote.image, ::readEmote)
          Buttons { Button(tr(R.string.settings_emotes_removeEmote), !form.busy) { drop(emote) } }
        }
      }
      Buttons {
        Button(tr(R.string.settings_emotes_createAll), staged.isNotEmpty() && !form.busy) {
          form.submit {
            for (emote in staged.toList()) {
              val image = emote.image.value.required()
              val scale =
                when {
                  image.height > 100 -> EmoteScale.EMOTE_SCALE_4X
                  image.height > 50 -> EmoteScale.EMOTE_SCALE_2X
                  else -> EmoteScale.EMOTE_SCALE_1X
                }
              api.createEmote(
                CreateEmoteRequest(
                  server_id = page.server,
                  name = emote.name.value,
                  images = listOf(image.toEmoteImage(scale)),
                  labels = labels.value,
                ),
                IMAGE_TIMEOUT,
              )
              drop(emote)
            }
            settings.leave(visit, Page.Emotes(page.server))
          }
        }
      }
    }
  }
}

/** The picture's file name without its extension. */
private fun fileName(context: Context, uri: Uri): String =
  try {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
      if (it.moveToFirst()) it.getString(0)?.substringBeforeLast('.') else null
    }
  } catch (_: SecurityException) {
    null
  } ?: ""
