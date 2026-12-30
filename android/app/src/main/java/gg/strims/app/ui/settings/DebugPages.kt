// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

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
import gg.strims.app.rpc.required
import gg.strims.app.session.root
import gg.strims.app.ui.InputError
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
  PageColumn("Debug", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enable = remember { form.field(saved.enable_mock_streams) }
      val network = remember { form.field<ByteString?>(saved.mock_stream_network_key) }
      FormGroup(form) {
        ToggleRow("Enable mock streams", enable)
        NetworkRow(settings, "Mock stream network", network, allowNone = true)
        Buttons {
          Button("Save Changes", form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(enable.value, network.value ?: ByteString.EMPTY))) }
          }
        }
        ForwardLink("Mock streams") { settings.open(Page.MockStreams) }
      }
    }
  }
}

private val durations =
  listOf(
    60_000 to "1 minute",
    300_000 to "5 minutes",
    600_000 to "10 minutes",
    1_800_000 to "30 minutes",
    3_600_000 to "1 hour",
  )

private fun formatDuration(ms: Int): String =
  when {
    ms == 0 -> "none"
    ms % 3_600_000 == 0 -> "${ms / 3_600_000} h"
    ms % 60_000 == 0 -> "${ms / 60_000} min"
    else -> "${ms / 1000.0} s"
  }

private val mockColumns =
  listOf(
    TableColumn("Network", 1.4f),
    TableColumn("ID", 0.7f),
    TableColumn("Bitrate", 1.2f),
    TableColumn("Interval"),
    TableColumn("Started", 1.2f),
    TableColumn("Timeout"),
    TableColumn("Segments"),
    TableColumn("Listed", 0.8f),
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
  val bitrate = remember { form.field("6000", within(0L..50_000L, "Bitrate", "kbps")) }
  val interval = remember { form.field("1000", within(100L..10_000L, "Segment interval", "ms")) }
  val timeout = remember { form.field(durations.first().first) }
  val network = remember { form.field(null, networkRequired) }
  PageColumn("Mock stream", settings.back(Page.MockStreams)) {
    FormGroup(form) {
      NumberRow("Bitrate (kbps)", bitrate, required = true)
      NumberRow("Segment interval (ms)", interval, required = true)
      SelectRow("Duration", timeout, durations)
      NetworkRow(settings, "Network", network)
      Buttons {
        Button("Start mock stream", !form.busy) {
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
      TableRow(mockColumns.map { it.title.uppercase() }, mockColumns, header = true, last = false)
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
            if (stream.listing_id != null) "yes" else "no",
          ),
          mockColumns,
          header = false,
          last = i == rows.lastIndex,
          menu =
            listOf(
              MenuItem("Stop") {
                task.run("Error stopping the stream") {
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

private fun within(range: LongRange, what: String, unit: String): (String) -> String? = {
  val n = it.trim().toLongOrNull()
  when {
    it.isBlank() -> "$what is required"
    n == null || n < range.first -> "$what must be at least ${range.first} $unit"
    n > range.last -> "$what must be at most ${range.last} $unit"
    else -> null
  }
}
