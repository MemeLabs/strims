// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.rpc.required
import gg.strims.app.settings.base32
import gg.strims.app.settings.decodeBase32
import gg.strims.app.ui.InputError
import gg.strims.app.ui.tr
import gg.strims.autoseed.v1.Config
import gg.strims.autoseed.v1.CreateRuleRequest
import gg.strims.autoseed.v1.DeleteRuleRequest
import gg.strims.autoseed.v1.GetRuleRequest
import gg.strims.autoseed.v1.Rule
import gg.strims.autoseed.v1.SetConfigRequest
import gg.strims.autoseed.v1.UpdateRuleRequest
import okio.ByteString.Companion.encodeUtf8

@Composable
internal fun AutoseedPage(settings: Settings) {
  val api = settings.frontend.autoseed
  val config = loaded { api.getConfig().config.required() }
  PageColumn(tr(R.string.settings_autoseed_heading), null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enable = remember { form.field(saved.enable) }
      FormGroup(form) {
        ToggleRow(tr(R.string.settings_form_enable), enable)
        Buttons {
          Button(tr(R.string.settings_form_save), form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(enable.value))) }
          }
        }
        ForwardLink(tr(R.string.settings_autoseed_rules)) { settings.open(Page.AutoseedRules) }
      }
    }
  }
}

@Composable
internal fun AutoseedRulesPage(settings: Settings) {
  val visit = LocalVisit.current
  val api = settings.frontend.autoseed
  val task = remember { Task(settings.scope) }
  val rules = loaded { api.listRules().rules }
  TablePage(
    tr(R.string.settings_autoseed_rules),
    settings.back(Page.AutoseedRules),
    rules,
    task,
    listOf(TableColumn(R.string.settings_form_label), TableColumn(R.string.settings_form_id)),
    id = { it.id },
    menu = { rule ->
      listOf(
        MenuItem(R.string.common_delete) {
          task.run(Phrase(R.string.settings_autoseed_deleteError)) {
            api.deleteRule(DeleteRuleRequest(rule.id))
            rules.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu(
        tr(R.string.common_create),
        MenuItem(R.string.settings_autoseed_createRule) { settings.open(Page.NewAutoseedRule(empty = false)) },
      )
    },
    onEmpty = { settings.leave(visit, Page.NewAutoseedRule(empty = true)) },
    onOpen = { settings.open(Page.EditAutoseedRule(it.id)) },
  ) {
    listOf(it.label, it.swarm_id.base32())
  }
}

@Composable
internal fun NewAutoseedRulePage(settings: Settings, page: Page.NewAutoseedRule) =
  PageColumn(tr(R.string.settings_autoseed_createRule), settings.back(page)) {
    AutoseedRuleForm(settings, page, Rule(), tr(R.string.settings_autoseed_createRule)) {
      settings.frontend.autoseed.createRule(CreateRuleRequest(it))
    }
  }

@Composable
internal fun EditAutoseedRulePage(settings: Settings, page: Page.EditAutoseedRule) {
  val api = settings.frontend.autoseed
  val rule = loaded { api.getRule(GetRuleRequest(page.id)).rule.required() }
  PageColumn(tr(R.string.settings_autoseed_editRule), settings.back(page)) {
    rule.error?.let { InputError(it) }
    rule.value?.let { saved ->
      AutoseedRuleForm(settings, page, saved, tr(R.string.settings_autoseed_updateRule)) {
        api.updateRule(UpdateRuleRequest(page.id, it))
      }
    }
  }
}

@Composable
private fun AutoseedRuleForm(
  settings: Settings,
  page: Page,
  saved: Rule,
  action: String,
  save: suspend (Rule) -> Unit,
) {
  val visit = LocalVisit.current
  val form = remember { Form(settings.scope) }
  val label = remember { form.field(saved.label, required(R.string.settings_form_labelRequired)) }
  val network = remember { form.field(saved.network_key.takeIf { it.size > 0 }, networkRequired) }
  val swarm = remember {
    form.field(saved.swarm_id.base32()) {
      if (it.isBlank()) Phrase(R.string.settings_autoseed_swarmIdRequired)
      else if (it.decodeBase32() == null) Phrase(R.string.settings_autoseed_swarmIdInvalid) else null
    }
  }
  val salt = remember { form.field(saved.salt.utf8()) }
  FormGroup(form) {
    TextRow(tr(R.string.settings_form_label), label, tr(R.string.settings_form_label), required = true)
    NetworkRow(settings, tr(R.string.settings_form_network), network)
    TextRow(tr(R.string.settings_autoseed_swarmId), swarm, tr(R.string.settings_autoseed_swarmId), required = true)
    TextRow(tr(R.string.settings_autoseed_salt), salt, tr(R.string.settings_autoseed_salt))
    Buttons {
      Button(action, form.dirty && !form.busy) {
        form.submit {
          save(
            Rule(
              network_key = network.value.required(),
              swarm_id = swarm.value.decodeBase32().required(),
              salt = salt.value.encodeUtf8(),
              label = label.value,
            )
          )
          settings.leave(visit, Page.AutoseedRules)
        }
      }
    }
  }
}
