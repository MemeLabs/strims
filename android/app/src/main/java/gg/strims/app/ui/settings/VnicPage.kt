// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import gg.strims.app.rpc.required
import gg.strims.app.settings.formatRate
import gg.strims.app.settings.parseRate
import gg.strims.app.settings.rateProblem
import gg.strims.app.ui.InputError
import gg.strims.vnic.v1.Config
import gg.strims.vnic.v1.SetConfigRequest

@Composable
internal fun VnicPage(settings: Settings) {
  val api = settings.frontend.vnic
  val config = loaded { api.getConfig().config.required() }
  PageColumn("VNIC", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val rate = remember { form.field(formatRate(saved.max_upload_bytes_per_second.toULong()), ::rateProblem) }
      val peers = remember {
        form.field("${saved.max_peers.toUInt()}") {
          if (it.isBlank()) "Value is required"
          else if (it.trim().toUIntOrNull() == null) "Enter a whole number from 0 to ${UInt.MAX_VALUE}"
          else null
        }
      }
      FormGroup(form) {
        TextRow("Max Upload Rate", rate, "ex. 50mbps", required = true, description = "0Bps for no limit")
        NumberRow("Max Peers", peers, "ex. 25", required = true, description = "0 for no limit")
        Buttons {
          Button("Store Config", form.dirty && !form.busy) {
            form.save {
              val bytes = parseRate(rate.value).required().toLong()
              api.setConfig(SetConfigRequest(Config(bytes, peers.value.trim().toUInt().toInt())))
            }
          }
        }
      }
    }
  }
}
