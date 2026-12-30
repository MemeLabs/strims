// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.annotation.StringRes
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.session.root
import gg.strims.app.ui.InputError
import gg.strims.app.ui.tr
import gg.strims.debug.v1.Config
import gg.strims.debug.v1.SetConfigRequest
import gg.strims.debug.v1.StartMockStreamRequest
import gg.strims.debug.v1.StopMockStreamRequest
import java.text.DateFormat
import java.util.Date
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import okio.ByteString

@Composable
internal fun DebugPage(settings: Settings) {
  val api = settings.frontend.debug
  val config = loaded { api.getConfig().config.required() }
  PageColumn(tr(R.string.settings_debug_heading), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enable = remember { form.field(saved.enable_mock_streams) }
      val network = remember { form.field<ByteString?>(saved.mock_stream_network_key) }
      FormGroup(form) {
        ToggleRow(tr(R.string.settings_debug_enableMockStreams), enable)
        NetworkRow(settings, tr(R.string.settings_debug_mockStreamNetwork), network, allowNone = true)
        Buttons {
          Button(tr(R.string.settings_form_save), form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(enable.value, network.value ?: ByteString.EMPTY))) }
          }
        }
        ForwardLink(tr(R.string.settings_debug_mockStreams)) { settings.open(Page.MockStreams) }
      }
    }
  }
}

@Composable
private fun durations(): List<Pair<Int, String>> =
  listOf(1, 5, 10, 30).map { it * 60_000 to tr(R.string.settings_debug_minutes, "count" to it) } +
    (3_600_000 to tr(R.string.settings_debug_hours, "count" to 1))

@Composable
private fun formatDuration(ms: Int): String =
  when {
    ms == 0 -> tr(R.string.settings_debug_noTimeout)
    ms % 3_600_000 == 0 -> "${ms / 3_600_000} h"
    ms % 60_000 == 0 -> "${ms / 60_000} min"
    else -> "${ms / 1000.0} s"
  }

private val mockColumns =
  listOf(
    TableColumn(R.string.settings_form_network, 1.4f),
    TableColumn(R.string.settings_form_id, 0.7f),
    TableColumn(R.string.settings_debug_bitrate, 1.2f),
    TableColumn(R.string.settings_debug_interval),
    TableColumn(R.string.settings_debug_started, 1.2f),
    TableColumn(R.string.settings_debug_timeout),
    TableColumn(R.string.settings_debug_segments),
    TableColumn(R.string.settings_debug_listed, 0.8f),
  )

@Composable
internal fun MockStreamsPage(settings: Settings) {
  val api = settings.frontend.debug
  val task = remember { Task(settings.scope) }
  val streams = loaded { api.listMockStreams().mock_streams }
  val names = loaded {
    settings.frontend.networks.list().networks.mapNotNull { it.root() }.associate { it.key to it.subject }
  }
  val lifecycle = LocalLifecycleOwner.current.lifecycle
  LaunchedEffect(streams) {
    lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
      while (true) {
        delay(2.seconds)
        streams.refresh()
      }
    }
  }
  val form = remember { Form(settings.scope) }
  val bitrate = remember {
    form.field(
      "6000",
      within(
        0L..50_000L,
        R.string.settings_debug_bitrateRequired,
        R.string.settings_debug_bitrateMin,
        R.string.settings_debug_bitrateMax,
      ),
    )
  }
  val interval = remember {
    form.field(
      "1000",
      within(
        100L..10_000L,
        R.string.settings_debug_intervalRequired,
        R.string.settings_debug_intervalMin,
        R.string.settings_debug_intervalMax,
      ),
    )
  }
  val timeout = remember { form.field(60_000) }
  val network = remember { form.field(null, networkRequired) }
  PageColumn(tr(R.string.settings_debug_mockStream), settings.back(Page.MockStreams)) {
    FormGroup(form) {
      NumberRow(tr(R.string.settings_debug_bitrateInput), bitrate, required = true)
      NumberRow(tr(R.string.settings_debug_intervalInput), interval, required = true)
      SelectRow(tr(R.string.settings_debug_duration), timeout, durations())
      NetworkRow(settings, tr(R.string.settings_form_network), network)
      Buttons {
        Button(tr(R.string.settings_debug_startMockStream), !form.busy) {
          form.submit {
            api.startMockStream(
              StartMockStreamRequest(bitrate.number, interval.number, timeout.value, network.value.required())
            )
            streams.reload()
          }
        }
      }
    }
    (streams.error ?: task.error)?.let { InputError(it) }
    val rows = streams.value.orEmpty()
    if (rows.isEmpty()) return@PageColumn
    Column(Modifier.horizontalScroll(rememberScrollState()).width(900.dp).padding(top = 10.dp)) {
      TableRow(mockColumns.map { tr(it.title).uppercase() }, mockColumns, header = true, last = false)
      rows.forEachIndexed { i, stream ->
        TableRow(
          listOf(
            names.value?.get(stream.network_key) ?: stream.network_key.base64().take(8),
            "${stream.id.toULong()}",
            "${stream.bitrate_kbps} kbps",
            "${stream.segment_interval_ms} ms",
            DateFormat.getTimeInstance().format(Date(stream.started_at / 1_000_000)),
            formatDuration(stream.timeout_ms),
            "${stream.segments}",
            if (stream.listing_id != null) tr(R.string.common_yes) else tr(R.string.common_no),
          ),
          mockColumns,
          header = false,
          last = i == rows.lastIndex,
          menu =
            listOf(
              MenuItem(R.string.settings_debug_stop) {
                task.run(Phrase(R.string.settings_debug_stopError)) {
                  api.stopMockStream(StopMockStreamRequest(stream.id))
                  streams.reload()
                }
              }
            ),
        )
      }
    }
  }
}

private fun within(
  range: LongRange,
  @StringRes required: Int,
  @StringRes tooLow: Int,
  @StringRes tooHigh: Int,
): (String) -> Phrase? = {
  val n = it.trim().toLongOrNull()
  when {
    it.isBlank() -> Phrase(required)
    n == null || n < range.first -> Phrase(tooLow, "min" to "${range.first}")
    n > range.last -> Phrase(tooHigh, "max" to "${range.last}")
    else -> null
  }
}
