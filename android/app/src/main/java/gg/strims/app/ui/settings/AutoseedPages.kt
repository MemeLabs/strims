// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import gg.strims.app.rpc.required
import gg.strims.app.settings.base32
import gg.strims.app.settings.decodeBase32
import gg.strims.app.ui.InputError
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
  PageColumn("Autoseed", null) {
    config.error?.let { InputError(it) }
    config.value?.let { saved ->
      val form = remember { Form(settings.scope) }
      val enable = remember { form.field(saved.enable) }
      FormGroup(form) {
        ToggleRow("Enable", enable)
        Buttons {
          Button("Save Changes", form.dirty && !form.busy) {
            form.save { api.setConfig(SetConfigRequest(Config(enable.value))) }
          }
        }
        ForwardLink("Autoseed rules") { settings.open(Page.AutoseedRules) }
      }
    }
  }
}

@Composable
internal fun AutoseedRulesPage(settings: Settings) {
  val api = settings.frontend.autoseed
  val task = remember { Task(settings.scope) }
  val rules = loaded { api.listRules().rules }
  TablePage(
    "Autoseed Rules",
    settings.back(Page.AutoseedRules),
    rules,
    task,
    listOf(TableColumn("Label"), TableColumn("ID")),
    id = { it.id },
    menu = { rule ->
      listOf(
        MenuItem("Delete") {
          task.run("Error deleting the rule") {
            api.deleteRule(DeleteRuleRequest(rule.id))
            rules.reload()
          }
        }
      )
    },
    controls = {
      TitleMenu("Create", MenuItem("Create Rule") { settings.open(Page.NewAutoseedRule(empty = false)) })
    },
    onEmpty = { settings.leave(Page.AutoseedRules, Page.NewAutoseedRule(empty = true)) },
    onOpen = { settings.open(Page.EditAutoseedRule(it.id)) },
  ) {
    listOf(it.label, it.swarm_id.base32())
  }
}

@Composable
internal fun NewAutoseedRulePage(settings: Settings, page: Page.NewAutoseedRule) =
  PageColumn("Create Rule", settings.back(page)) {
    AutoseedRuleForm(settings, page, Rule(), "Create Rule") {
      settings.frontend.autoseed.createRule(CreateRuleRequest(it))
    }
  }

@Composable
internal fun EditAutoseedRulePage(settings: Settings, page: Page.EditAutoseedRule) {
  val api = settings.frontend.autoseed
  val rule = loaded { api.getRule(GetRuleRequest(page.id)).rule.required() }
  PageColumn("Edit Rule", settings.back(page)) {
    rule.error?.let { InputError(it) }
    rule.value?.let { saved ->
      AutoseedRuleForm(settings, page, saved, "Update Rule") { api.updateRule(UpdateRuleRequest(page.id, it)) }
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
  val form = remember { Form(settings.scope) }
  val label = remember { form.field(saved.label, required("Label is required")) }
  val network = remember { form.field(saved.network_key.takeIf { it.size > 0 }, networkRequired) }
  val swarm = remember {
    form.field(saved.swarm_id.base32()) {
      if (it.isBlank()) "Swarm ID is required"
      else if (it.decodeBase32() == null) "Swarm ID must be base32 (A-Z and 2-7)"
      else null
    }
  }
  val salt = remember { form.field(saved.salt.utf8()) }
  FormGroup(form) {
    TextRow("Label", label, "Label", required = true)
    NetworkRow(settings, "Network", network)
    TextRow("Swarm ID", swarm, "Swarm ID", required = true)
    TextRow("Salt", salt, "Salt")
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
          settings.leave(page, Page.AutoseedRules)
        }
      }
    }
  }
}
