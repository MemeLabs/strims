// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.settings.formatRate
import gg.strims.app.settings.parseRate
import gg.strims.app.settings.rateProblem
import gg.strims.app.ui.InputError
import gg.strims.app.ui.tr
import gg.strims.vnic.v1.Config
import gg.strims.vnic.v1.SetConfigRequest

@Composable
internal fun VnicPage(settings: Settings) {
  val api = settings.frontend.vnic
  val config = loaded { api.getConfig().config.required() }
  PageColumn(tr(R.string.settings_vnic_heading), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val rate = remember { form.field(formatRate(saved.max_upload_bytes_per_second.toULong()), ::rateProblem) }
      val peers = remember {
        form.field("${saved.max_peers.toUInt()}") {
          if (it.isBlank()) Phrase(R.string.settings_form_valueRequired)
          else if (it.trim().toUIntOrNull() == null)
            Phrase(R.string.settings_vnic_maxPeersInvalid, "max" to "${UInt.MAX_VALUE}")
          else null
        }
      }
      FormGroup(form) {
        TextRow(
          tr(R.string.settings_vnic_maxUploadRate),
          rate,
          tr(R.string.settings_vnic_maxUploadRatePlaceholder),
          required = true,
          description = tr(R.string.settings_vnic_maxUploadRateDescription),
        )
        NumberRow(
          tr(R.string.settings_vnic_maxPeers),
          peers,
          tr(R.string.settings_vnic_maxPeersPlaceholder),
          required = true,
          description = tr(R.string.settings_vnic_maxPeersDescription),
        )
        Buttons {
          Button(tr(R.string.settings_form_store), form.dirty && !form.busy) {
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
